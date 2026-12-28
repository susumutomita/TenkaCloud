//! Creating, adopting, halting and removing environments. The unit is retained before anything it
//! names can exist, and given up only after all of it is confirmed gone.

use std::fs;
use std::io::Write;
use std::rc::Rc;

use tenkacloud_core::engine::Retain;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::Job;
use tenkacloud_core::{bail, fail};
use tenkacloud_files::{create_new, io_fault, lstat};
use tenkacloud_network::{NetworkPlan, assert_no_network_overlap};

use super::halts::REMOVED;
use super::latch::Latch;
use super::plans::{Owned, Planned, has_routes, retained_isolated};
use super::{Engine, Started, missing};
use crate::compose::{ComposeAction, DAEMON_UNAVAILABLE, is_daemon_unavailable, placeholders};
use crate::definition::DockerDefinition;
use crate::runtime_directory::{master_secret, remove_runtime_files, secret_env};
use crate::unit::ComposeUnit;
use crate::writable::{needs_container, write_copies};

fn write_compose(unit: &ComposeUnit, text: &str) -> Result<()> {
    let path = &unit.compose_path;
    let written = create_new(path).and_then(|mut file| file.write_all(text.as_bytes()));
    written.map_err(|error| io_fault(path, &error))
}

fn read_compose(unit: &ComposeUnit) -> Result<String> {
    let path = &unit.compose_path;
    fs::read_to_string(path).map_err(|error| io_fault(path, &error))
}

/// The first failure is what the organizer has to fix. Ownership stays recorded, so the next
/// deployment removes what is left before it starts again.
fn startup_cleanup_failure(startup: &Fault, cleanup: &Fault) -> Fault {
    if is_daemon_unavailable(startup) {
        return Fault::internal(DAEMON_UNAVAILABLE);
    }
    Fault::internal(format!(
        "{startup} Removing the partial environment also failed ({cleanup}); ownership is retained and retrying the deployment removes it first."
    ))
}

impl Engine {
    pub(super) async fn start(self: &Rc<Self>, job: &Job, retain: Retain<'_>) -> Result<()> {
        // A failure keeps it until the containers are gone: whoever waits for it then finds an
        // environment without any.
        let mut admission = Some(self.admissions.close(&job.job_id));
        let mut job = job.clone();
        self.assert_not_pinned_isolated(&job)?;
        self.assert_isolation_enabled()?;
        self.await_halt(&mut job).await?;
        self.revoke(&job.job_id);
        if job.unit.is_some() {
            fail!("A retained environment must be resumed, never recreated.");
        }
        let definition = DockerDefinition::parse(&job.definition)?;
        let requirement = definition.problem.compatibility.as_ref();
        // Asked on deployment, never on host startup.
        self.containers.assert_available(requirement).await?;
        if self.isolation_required(&job)? {
            self.guard.preflight().await?;
        }
        let prepared = self.prepare_start(&job, &mut *retain).await;
        let (planned, guarded) = prepared.inspect_err(|_| self.release_networks(&job.job_id))?;
        let guarded = guarded.as_ref();
        let started = self
            .run_start(&job, planned, guarded, &mut admission, &mut *retain)
            .await;
        match started {
            Ok(()) => Ok(()),
            Err(failure) => {
                let (unit, fault) = *failure;
                Err(self
                    .clean_failed_start(&job, &unit, guarded, retain, fault)
                    .await)
            }
        }
    }

    pub(super) fn release_networks(&self, job_id: &str) {
        self.reservations.borrow_mut().remove(job_id);
    }

    /// Everything that can be refused before this host owns something.
    async fn prepare_start(
        &self,
        job: &Job,
        retain: Retain<'_>,
    ) -> Result<(Planned, Option<NetworkPlan>)> {
        let subnets = self.allocate_networks(job).await?;
        let planned = self.plan(job, true, subnets, true)?;
        let unit = &planned.started.unit;
        let guarded = self.guard_plan(job, unit)?;
        let refused = match &guarded {
            Some(plan) => {
                let occupied = self.guard.occupied_routes(None).await;
                occupied.and_then(|occupied| assert_no_network_overlap(plan, &occupied))
            }
            None => Ok(()),
        };
        if let Err(fault) = refused {
            remove_runtime_files(&self.data, &job.job_id, &unit.compose_path)?;
            return Err(fault);
        }
        // An interrupted earlier start may have left its file; nothing of it was retained.
        if lstat(&unit.compose_path)?.is_some() {
            fs::remove_file(&unit.compose_path)
                .map_err(|error| io_fault(&unit.compose_path, &error))?;
        }
        write_compose(unit, &planned.compose_text)?;
        retain(Some(unit.text()?))?;
        Ok((planned, guarded))
    }

    /// From the first command to the admission. A failure returns the unit to remove.
    async fn run_start(
        self: &Rc<Self>,
        job: &Job,
        planned: Planned,
        guarded: Option<&NetworkPlan>,
        admission: &mut Option<Latch>,
        retain: Retain<'_>,
    ) -> Result<(), Box<(ComposeUnit, Fault)>> {
        let unit = planned.started.unit.clone();
        let started = async {
            let master = master_secret(&planned.directory, &*self.platform)?;
            let secrets = secret_env(&master, &job.problem_id, &unit.secret_env)?;
            write_copies(&planned.directory, &planned.writable)?;
            if let Some(plan) = guarded {
                self.guard.install(plan).await?;
            }
            self.assert_same_grant(job, &unit, guarded)?;
            self.containers
                .run(&unit, ComposeAction::Up, &secrets)
                .await?;
            self.audit(guarded).await?;
            self.admit(job, planned, guarded).await?;
            // Publications wait for admissions, this one included.
            drop(admission.take());
            if guarded.is_some() && self.ledger().is_some() {
                self.reconcile_publications(&job.event_id, None, None)
                    .await?;
                let started = self.running(&job.job_id).ok_or_else(missing)?;
                retain(Some(started.unit.text()?))?;
            }
            Ok(())
        };
        let started: Result<()> = started.await;
        started.map_err(|fault| Box::new((unit, fault)))
    }

    /// Opens what a running environment needs and admits it once it answers.
    async fn admit(
        self: &Rc<Self>,
        job: &Job,
        planned: Planned,
        guarded: Option<&NetworkPlan>,
    ) -> Result<()> {
        let Planned {
            started, relays, ..
        } = planned;
        self.open_relays(job, &started.unit, relays).await?;
        self.containers.ready(&started.problem.verify_url).await?;
        let mut answered: Vec<&String> = Vec::new();
        for url in started.problem.challenge_endpoints.values() {
            if !answered.contains(&url) {
                self.containers.ready(url).await?;
                answered.push(url);
            }
        }
        self.audit(guarded).await?;
        self.assert_same_grant(job, &started.unit, guarded)?;
        self.admit_running(job, Rc::new(started)).await
    }

    async fn audit(&self, guarded: Option<&NetworkPlan>) -> Result<()> {
        match guarded {
            Some(plan) => self.guard.audit(plan).await,
            None => Ok(()),
        }
    }

    /// Internet access may be granted or revoked while an environment starts. Publications are
    /// not compared: they are reconciled after the admission.
    fn assert_same_grant(
        &self,
        job: &Job,
        unit: &ComposeUnit,
        installed: Option<&NetworkPlan>,
    ) -> Result<()> {
        let current = self.guard_plan(job, unit)?;
        if installed.map(|plan| &plan.egress_routes)
            != current.as_ref().map(|plan| &plan.egress_routes)
        {
            bail!(409, "Competition network policy is changing");
        }
        Ok(())
    }

    pub(super) async fn clean_failed_start(
        self: &Rc<Self>,
        job: &Job,
        unit: &ComposeUnit,
        guarded: Option<&NetworkPlan>,
        retain: Retain<'_>,
        fault: Fault,
    ) -> Fault {
        self.revoke(&job.job_id);
        let mut quarantine = Ok(());
        if let Some(plan) = guarded {
            quarantine = self.guard.quarantine(plan).await;
        }
        let removed = async {
            // Only the names matter here: cleanup must not depend on the secret that may have
            // caused the failure.
            let variables = placeholders(unit, "tenkacloud-host-cleanup");
            self.containers
                .run(unit, ComposeAction::Down, &variables)
                .await?;
            if let Some(plan) = guarded {
                // A retry must resume from guard removal, not from networks that are gone.
                let mut removed = unit.clone();
                removed.teardown = Some("down".into());
                retain(Some(removed.text()?))?;
                self.guard.remove(plan).await?;
            }
            self.remove_files(&job.job_id, unit).await?;
            retain(None)?;
            self.release_networks(&job.job_id);
            Ok(())
        };
        let removed: Result<()> = removed.await;
        match (removed, quarantine) {
            (Ok(()), Ok(())) => fault,
            (Ok(()), Err(quarantine)) => self.aggregate(
                "Startup failed; cleanup completed after a quarantine error.",
                &[fault, quarantine],
            ),
            (Err(cleanup), Ok(())) => startup_cleanup_failure(&fault, &cleanup),
            (Err(cleanup), Err(quarantine)) => {
                let cleanup = self.aggregate(
                    "Quarantine or teardown could not be confirmed.",
                    &[quarantine, cleanup],
                );
                startup_cleanup_failure(&fault, &cleanup)
            }
        }
    }

    /// Halts a retained isolated environment that this host cannot isolate, so that it does not
    /// keep running, and refuses it.
    async fn refuse_pinned_isolation(self: &Rc<Self>, job: &mut Job) -> Result<()> {
        let Err(refused) = self.assert_not_pinned_isolated(job) else {
            return Ok(());
        };
        let Some(unit) = retained_isolated(job) else {
            return Err(refused);
        };
        self.await_halt(job).await?;
        self.revoke(&job.job_id);
        Err(self.halt(job, &unit, refused).await)
    }

    /// Adopts an environment that kept running while no host was.
    pub(super) async fn recover(self: &Rc<Self>, job: &Job) -> Result<()> {
        let _admission = self.admissions.close(&job.job_id);
        let mut job = job.clone();
        self.refuse_pinned_isolation(&mut job).await?;
        self.assert_isolation_enabled()?;
        self.await_halt(&mut job).await?;
        self.revoke(&job.job_id);
        self.assert_internet_declaration(&job)?;
        let recorded = self.recorded_unit(&job)?;
        if recorded.teardown.is_some() {
            fail!("{REMOVED}");
        }
        let adopted = self.adopt(&job).await;
        self.halted(&job, &recorded, adopted).await
    }

    async fn adopt(self: &Rc<Self>, job: &Job) -> Result<()> {
        let plan = self.plan(job, true, None, false)?;
        let unit = self.validated_unit(job, &plan.started.unit)?;
        if let Some(subnets) = &unit.network_subnets {
            let reserved = subnets.values().cloned().collect();
            self.reservations
                .borrow_mut()
                .insert(job.job_id.clone(), reserved);
        }
        if read_compose(&unit)? != plan.compose_text {
            fail!("Recorded runtime composition changed; refusing to adopt it.");
        }
        let guarded = self.admit_guard(job, &unit).await?;
        if !self.containers.is_running(&unit).await? {
            fail!(
                "The recorded problem environment is not running. Retry deployment from the host console."
            );
        }
        self.admit(job, plan, guarded.as_ref()).await
    }

    /// Installs or verifies the guard of a retained environment before it is used again.
    async fn admit_guard(&self, job: &Job, unit: &ComposeUnit) -> Result<Option<NetworkPlan>> {
        let guarded = self.guard_plan(job, unit)?;
        if guarded.is_none() && self.isolation_required(job)? {
            fail!(
                "An existing unguarded environment cannot be adopted as isolated. Stop and retire it before a new isolated deployment."
            );
        }
        if let Some(plan) = &guarded {
            // Host LAN or VPN routes may have moved while the environment was retained.
            let occupied = self.guard.occupied_routes(Some(plan)).await?;
            assert_no_network_overlap(plan, &occupied)?;
            self.guard.install(plan).await?;
            self.guard.audit(plan).await?;
        }
        Ok(guarded)
    }

    /// Ends a failed operation. An isolated environment never keeps running after one.
    async fn halted<T>(
        self: &Rc<Self>,
        job: &Job,
        unit: &ComposeUnit,
        result: Result<T>,
    ) -> Result<T> {
        match result {
            Err(fault) if unit.isolated() => Err(self.halt(job, unit, fault).await),
            Err(fault) => {
                self.revoke(&job.job_id);
                Err(fault)
            }
            result => result,
        }
    }

    /// The environment of `job` with proof that its files are the ones this host wrote.
    pub(super) async fn owned(self: &Rc<Self>, job: &Job, verify_sources: bool) -> Result<Owned> {
        let recorded = self.recorded_unit(job)?;
        if recorded.teardown.is_some() {
            fail!("{REMOVED}");
        }
        match self.owned_unchanged(job, verify_sources) {
            Err(fault) if recorded.isolated() => Err(self.halt(job, &recorded, fault).await),
            owned => owned,
        }
    }

    /// Removes the environment. It works after a catalog update too: the retained composition,
    /// not today's file, is what was created.
    pub(super) async fn stop(self: &Rc<Self>, job: &Job) -> Result<()> {
        let mut job = job.clone();
        self.await_halt(&mut job).await?;
        self.revoke(&job.job_id);
        let recorded = self.recorded_unit(&job)?;
        let mut down = recorded.removed();
        let removed = self.remove(&mut job, &mut down).await;
        match removed {
            // No workload remains to halt, and a reset would need the removed networks.
            Err(fault) if recorded.isolated() && down => Err(self.retain_removed(&job, fault)),
            Err(fault) if recorded.isolated() => Err(self.halt(&job, &recorded, fault).await),
            removed => removed,
        }
    }

    /// `down` tells whether the containers are confirmed gone, also when this fails later.
    async fn remove(self: &Rc<Self>, job: &mut Job, down: &mut bool) -> Result<()> {
        let plan = self.plan(job, false, None, true)?;
        let unit = self.validated_unit(job, &plan.started.unit)?;
        if !*down {
            if unit.isolated() {
                self.withdraw_publications(job).await?;
            }
            // Only a missing file is written again. A different one is a conflict, never
            // something to run or overwrite.
            if lstat(&unit.compose_path)?.is_none() {
                write_compose(&unit, &plan.compose_text)?;
            }
            if read_compose(&unit)? != plan.compose_text {
                fail!("Recorded runtime composition changed; refusing unsafe cleanup.");
            }
            // Compose reads the names even now, but a lost secret must not prevent the cleanup.
            let variables = placeholders(&unit, "tenkacloud-host-cleanup");
            self.containers
                .run(&unit, ComposeAction::Down, &variables)
                .await?;
            *down = true;
        }
        if let Some(plan) = self.guard_plan(job, &unit)? {
            self.guard.remove(&plan).await?;
        }
        self.revoke(&job.job_id);
        self.release_networks(&job.job_id);
        self.remove_files(&job.job_id, &unit).await
    }

    /// The files of an environment whose containers are gone.
    async fn remove_files(&self, job_id: &str, unit: &ComposeUnit) -> Result<()> {
        let removed = remove_runtime_files(&self.data, job_id, &unit.compose_path);
        if !matches!(&removed, Err(fault) if needs_container(fault)) {
            return removed;
        }
        if let Err(fault) = self.containers.empty_copies(unit).await {
            self.platform.log(&fault.to_string());
            return removed;
        }
        remove_runtime_files(&self.data, job_id, &unit.compose_path)
    }

    /// Stops the containers and keeps them with their data.
    pub(super) async fn pause(self: &Rc<Self>, job: &Job) -> Result<()> {
        let mut job = job.clone();
        self.await_halt(&mut job).await?;
        self.revoke(&job.job_id);
        let Owned { unit, .. } = self.owned(&job, false).await?;
        let stopped = async {
            if unit.isolated() {
                self.withdraw_publications(&mut job).await?;
            }
            self.revoke(&job.job_id);
            let variables = placeholders(&unit, "tenkacloud-host-stop");
            self.containers
                .run(&unit, ComposeAction::Stop, &variables)
                .await
        };
        match stopped.await {
            // A revoked admission does not prove that anything stopped.
            Err(fault) if unit.isolated() => {
                let recorded = self.recorded_unit(&job)?;
                Err(self.halt(&job, &recorded, fault).await)
            }
            stopped => stopped,
        }
    }

    pub(super) async fn resume(self: &Rc<Self>, job: &Job) -> Result<()> {
        let mut job = job.clone();
        // A change that is being applied takes this environment for a stopped one.
        while let Some(change) = self.policy_changes.get(&job.event_id) {
            change.wait().await;
            self.reload(&mut job)?;
        }
        let admission = self.admissions.close(&job.job_id);
        self.refuse_pinned_isolation(&mut job).await?;
        self.assert_isolation_enabled()?;
        self.await_halt(&mut job).await?;
        self.revoke(&job.job_id);
        self.assert_internet_declaration(&job)?;
        let Owned { unit, plan } = self.owned(&job, true).await?;
        let guarded = self.admit_guard(&job, &unit).await;
        let guarded = self.halted(&job, &unit, guarded).await?;
        let master = master_secret(&plan.directory, &*self.platform)?;
        let secrets = secret_env(&master, &job.problem_id, &unit.secret_env)?;
        let resumed = async {
            self.containers
                .run(&unit, ComposeAction::Restart, &secrets)
                .await?;
            self.audit(guarded.as_ref()).await?;
            self.admit(&job, plan, guarded.as_ref()).await
        };
        let resumed = resumed.await;
        self.halted(&job, &unit, resumed).await?;
        // Publications wait for admissions, this one included.
        drop(admission);
        if guarded.is_some() && self.ledger().is_some() {
            let published = self.reconcile_publications(&job.event_id, None, None).await;
            self.halted(&job, &unit, published).await?;
        }
        Ok(())
    }

    /// Nothing of the environment may stay reachable while it is being stopped.
    async fn withdraw_publications(self: &Rc<Self>, job: &mut Job) -> Result<()> {
        if self.ledger().is_none() {
            let unit = ComposeUnit::of(job)?.ok_or_else(missing)?;
            let published = unit
                .published_service_ids
                .as_ref()
                .is_some_and(|ids| !ids.is_empty());
            if published || has_routes(&unit) {
                fail!(
                    "DMZ cleanup requires the existing host ledger; ownership and reservations were retained."
                );
            }
            return Ok(());
        }
        self.reconcile_publications(&job.event_id, None, Some(&job.job_id))
            .await?;
        let jobs = self.jobs()?;
        if let Some(retained) = jobs.into_iter().find(|entry| entry.job_id == job.job_id) {
            job.unit = retained.unit.or(job.unit.take());
        }
        Ok(())
    }

    /// Puts an environment into service. From here on only a fresh audit keeps it there.
    pub(super) async fn admit_running(&self, job: &Job, started: Rc<Started>) -> Result<()> {
        self.seal_vpn()?;
        self.public_views.borrow_mut().remove(&job.job_id);
        self.running
            .borrow_mut()
            .insert(job.job_id.clone(), Rc::clone(&started));
        if started.unit.isolated() {
            let plan = self.guard_plan(job, &started.unit)?.ok_or_else(missing)?;
            let now = self.platform.now();
            let proof = super::Proof {
                started: Rc::clone(&started),
                plan,
                verified_at: now,
                attempted_at: now,
            };
            self.proofs.borrow_mut().insert(job.job_id.clone(), proof);
        }
        if self.vpn().is_some() && !self.applying(&job.event_id) {
            self.reconcile_vpn().await?;
            if !self.is_current(&job.job_id, &started) {
                bail!(409, "Runtime admission changed during VPN preparation.");
            }
        }
        Ok(())
    }
}
