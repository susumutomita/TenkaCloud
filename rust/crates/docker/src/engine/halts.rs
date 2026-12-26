//! Isolation that can no longer be proven ends the environment: no more admissions, all traffic
//! dropped, the containers stopped. Whatever part of that fails, the environment stays recorded
//! and unreachable until a later attempt confirms the rest.

use std::collections::HashMap;
use std::rc::Rc;

use futures_util::FutureExt;
use futures_util::future::{LocalBoxFuture, Shared, join_all};
use tenkacloud_core::engine::NetworkRetention;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_core::{bail, fail};
use tenkacloud_network::{NetworkPlan, is_network_overlap};

use super::plans::{PINNED_ISOLATION_REFUSAL, is_isolation_required};
use super::{Engine, Proof, Started, missing};
use crate::compose::{ComposeAction, placeholders};
use crate::unit::ComposeUnit;

/// A halt is always the consequence of a failure, which it resolves to.
pub(super) type Halt = Shared<LocalBoxFuture<'static, Fault>>;

pub(super) struct Unconfirmed {
    job: Job,
    unit: ComposeUnit,
}

pub(super) const REMOVED: &str = "Competition workloads were removed, but guard cleanup could not be confirmed; retry its removal.";
const AUDIT_INTERVAL: i64 = 10_000;
const PROOF_LIFETIME: i64 = 60_000;

impl Engine {
    /// Stops handing out the environment, at once and without waiting for anything.
    pub(super) fn revoke(&self, job_id: &str) {
        if let Err(fault) = self.seal_vpn() {
            self.vpn_seal_failure.replace(Some(fault));
        }
        let relays = self.relays.borrow_mut().remove(job_id);
        if let Some((_, relays)) = relays {
            let mut closures = self.relay_closures.borrow_mut();
            closures.insert(job_id.to_owned(), relays.close());
        }
        self.public_views.borrow_mut().remove(job_id);
        self.running.borrow_mut().remove(job_id);
        self.proofs.borrow_mut().remove(job_id);
    }

    /// Halts an isolated environment, or joins the halt that is already under way.
    pub(super) fn halt(self: &Rc<Self>, job: &Job, unit: &ComposeUnit, fault: Fault) -> Halt {
        if let Some((_, pending)) = self.halts.borrow().get(&job.job_id) {
            return pending.clone();
        }
        self.record_unconfirmed(job, unit);
        let work = self.perform_halt(job.clone(), unit.clone(), fault);
        self.track_halt(vec![job.job_id.clone()], work)
    }

    fn record_unconfirmed(&self, job: &Job, unit: &ComposeUnit) {
        self.revoke(&job.job_id);
        let unconfirmed = Unconfirmed {
            job: job.clone(),
            unit: unit.clone(),
        };
        self.unconfirmed
            .borrow_mut()
            .insert(job.job_id.clone(), unconfirmed);
    }

    /// Runs `work` to its end whether or not anyone waits for it.
    fn track_halt(
        self: &Rc<Self>,
        jobs: Vec<String>,
        work: LocalBoxFuture<'static, Fault>,
    ) -> Halt {
        let id = self.next_id();
        let engine = Rc::clone(self);
        let halt = async move {
            let fault = work.await;
            engine
                .halts
                .borrow_mut()
                .retain(|_, (known, _)| *known != id);
            fault
        };
        let halt = halt.boxed_local().shared();
        let mut halts = self.halts.borrow_mut();
        for job_id in jobs {
            halts.insert(job_id, (id, halt.clone()));
        }
        self.platform.spawn(halt.clone().map(drop).boxed_local());
        halt
    }

    /// Everything before the returned future has happened when this returns: the environment is
    /// revoked, its quarantine has begun, and the ledger knows.
    fn perform_halt(
        self: &Rc<Self>,
        mut job: Job,
        mut unit: ComposeUnit,
        fault: Fault,
    ) -> LocalBoxFuture<'static, Fault> {
        self.revoke(&job.job_id);
        let mut failures = vec![fault.clone()];
        failures.extend(self.vpn_seal_failure.borrow().clone());
        job.status = JobStatus::Failed;
        job.error = Some(
            "Competition verification failed; quarantine and shutdown are pending confirmation."
                .into(),
        );
        let guarded = self.owned_plan(&job, &unit).unwrap_or_else(|fault| {
            failures.push(fault);
            None
        });
        let mut quarantine = self.quarantine(guarded.clone());
        // Polled once, it drops the traffic from now on, whatever the ledger does.
        let mut quarantined = (&mut quarantine).now_or_never();
        self.retain_failure(&job, &unit, &mut failures);
        let engine = Rc::clone(self);
        async move {
            let quarantined = match quarantined.take() {
                Some(quarantined) => quarantined,
                None => quarantine.await,
            };
            failures.extend(quarantined.err());
            match engine.stop_workload(&mut unit, guarded).await {
                Ok(()) => {
                    job.unit = unit.text().ok().or(job.unit);
                    job.status = JobStatus::Stopped;
                    job.error = Some(stopped_message(&fault));
                    engine.unconfirmed.borrow_mut().remove(&job.job_id);
                }
                Err(fault) => {
                    failures.push(fault);
                    job.status = JobStatus::Failed;
                    job.error = Some(
                        "Competition guard failed; quarantine or workload shutdown could not be confirmed."
                            .into(),
                    );
                }
            }
            engine.retain_failure(&job, &unit, &mut failures);
            engine.aggregate(job.error.as_deref().unwrap_or_default(), &failures)
        }
        .boxed_local()
    }

    fn quarantine(&self, plan: Option<NetworkPlan>) -> LocalBoxFuture<'static, Result<()>> {
        let guard = Rc::clone(&self.guard);
        async move {
            match plan {
                Some(plan) => guard.quarantine(&plan).await,
                None => Ok(()),
            }
        }
        .boxed_local()
    }

    async fn stop_workload(
        &self,
        unit: &mut ComposeUnit,
        guarded: Option<NetworkPlan>,
    ) -> Result<()> {
        let Some(plan) = guarded else {
            if unit.isolated() {
                fail!("Retained isolated shutdown scope could not be validated.");
            }
            let variables = placeholders(unit, "tenkacloud-guard-stop");
            return self
                .containers
                .run(unit, ComposeAction::Stop, &variables)
                .await;
        };
        self.guard.stop_owned(&plan).await?;
        self.guard.reset_stopped(&plan).await?;
        unit.public_network_routes = Some(serde_json::json!([]));
        Ok(())
    }

    fn retain_failure(&self, job: &Job, unit: &ComposeUnit, failures: &mut Vec<Fault>) {
        let retained = unit.text().and_then(|unit| {
            let Some(ledger) = self.ledger() else {
                return Ok(());
            };
            ledger.retain(&[NetworkRetention {
                job_id: job.job_id.clone(),
                unit,
                status: Some(job.status),
                error: job.error.clone(),
            }])
        });
        failures.extend(retained.err());
    }

    /// Records that only the guard and files of a removed environment are left.
    pub(super) fn retain_removed(&self, job: &Job, fault: Fault) -> Fault {
        let mut failures = vec![fault];
        match ComposeUnit::of(job).and_then(|unit| unit.ok_or_else(missing)) {
            Ok(mut unit) => {
                unit.teardown = Some("down".into());
                let mut job = job.clone();
                job.status = JobStatus::Failed;
                job.error = Some(REMOVED.into());
                self.retain_failure(&job, &unit, &mut failures);
            }
            Err(fault) => failures.push(fault),
        }
        self.aggregate(REMOVED, &failures)
    }

    /// Waits until no halt of the environment is under way, and repeats an unconfirmed one once.
    /// `job` is what the ledger holds afterwards.
    pub(super) async fn await_halt(self: &Rc<Self>, job: &mut Job) -> Result<()> {
        let mut waited = false;
        let mut retried = false;
        loop {
            let pending = self
                .halts
                .borrow()
                .get(&job.job_id)
                .map(|(_, halt)| halt.clone());
            if let Some(pending) = pending {
                waited = true;
                pending.await;
                // A failed publication may have replaced the halt that just ended.
                continue;
            }
            let unconfirmed = self
                .unconfirmed
                .borrow()
                .get(&job.job_id)
                .map(|unconfirmed| (unconfirmed.job.clone(), unconfirmed.unit.clone()));
            let Some((unconfirmed, unit)) = unconfirmed else {
                break;
            };
            if retried {
                bail!(
                    409,
                    "Competition shutdown is unconfirmed; admission remains revoked."
                );
            }
            retried = true;
            waited = true;
            let retry = Fault::internal("Retrying shutdown before a runtime operation.");
            self.halt(&unconfirmed, &unit, retry).await;
        }
        if waited {
            self.reload(job)?;
        }
        Ok(())
    }

    /// Makes `job` what the ledger holds now.
    pub(super) fn reload(&self, job: &mut Job) -> Result<()> {
        let mut jobs = self.jobs()?.into_iter();
        if let Some(retained) = jobs.find(|entry| entry.job_id == job.job_id) {
            *job = retained;
        }
        Ok(())
    }

    /// Halts every environment of a policy change that failed halfway.
    pub(super) fn halt_failed_change(
        self: &Rc<Self>,
        jobs: &[Job],
        previous: &HashMap<String, NetworkPlan>,
        fault: Fault,
    ) -> Halt {
        let mut existing = Vec::new();
        for job in jobs {
            self.revoke(&job.job_id);
            existing.extend(
                self.halts
                    .borrow()
                    .get(&job.job_id)
                    .map(|(_, halt)| halt.clone()),
            );
        }
        let engine = Rc::clone(self);
        let (affected, previous) = (jobs.to_vec(), previous.clone());
        let work = async move {
            join_all(existing).await;
            engine
                .perform_failed_change(&affected, &previous, fault)
                .await
        };
        let names = jobs.iter().map(|job| job.job_id.clone()).collect();
        self.track_halt(names, work.boxed_local())
    }

    pub(super) async fn perform_failed_change(
        self: &Rc<Self>,
        jobs: &[Job],
        previous: &HashMap<String, NetworkPlan>,
        fault: Fault,
    ) -> Fault {
        let mut failures = vec![fault.clone()];
        let mut affected = Vec::new();
        for job in jobs {
            match ComposeUnit::of(job).and_then(|unit| unit.ok_or_else(missing)) {
                Ok(unit) => {
                    self.record_unconfirmed(job, &unit);
                    affected.push((job, unit));
                }
                Err(fault) => failures.push(fault),
            }
        }
        // Every bridge first: a ledger write or a slow shutdown must not leave one open.
        let quarantines = affected
            .iter()
            .map(|(job, _)| self.quarantine(previous.get(&job.job_id).cloned()));
        failures.extend(
            join_all(quarantines)
                .await
                .into_iter()
                .filter_map(Result::err),
        );
        let halts = affected
            .into_iter()
            .map(|(job, unit)| self.perform_halt(job.clone(), unit, fault.clone()));
        failures.extend(join_all(halts).await);
        self.aggregate(
            "DMZ publication failed. Quarantine and shutdown were attempted; ownership was retained for verified recovery.",
            &failures,
        )
    }

    pub(super) fn all_halts_confirmed(&self, jobs: &[Job]) -> bool {
        let unconfirmed = self.unconfirmed.borrow();
        !jobs.iter().any(|job| unconfirmed.contains_key(&job.job_id))
    }

    /// Refuses every use of an environment whose last successful audit is too old, and starts
    /// the next audit in time. Never waits: hundreds of requests ask this every second.
    pub(super) fn assert_running_guard(self: &Rc<Self>, job: &Job) -> Result<()> {
        let Some(started) = self.running(&job.job_id) else {
            return Ok(());
        };
        if !started.unit.isolated() {
            if self.isolation_required(job)? {
                bail!(
                    409,
                    "This Docker environment has no required network isolation."
                );
            }
            return Ok(());
        }
        let now = self.platform.now();
        let proof = |read: fn(&Proof) -> i64| {
            let proofs = self.proofs.borrow();
            let proof = proofs.get(&job.job_id);
            let proof = proof.filter(|proof| Rc::ptr_eq(&proof.started, &started));
            proof.map(|proof| now - read(proof))
        };
        if proof(|proof| proof.attempted_at).is_none_or(|age| age >= AUDIT_INTERVAL) {
            self.schedule_audit(job, &started);
        }
        if proof(|proof| proof.verified_at).is_none_or(|age| age > PROOF_LIFETIME) {
            let expired = Fault::internal("Competition network verification expired.");
            drop(self.halt(job, &started.unit, expired));
            bail!(
                409,
                "Competition network verification expired; runtime access was revoked."
            );
        }
        if self.applying(&job.event_id) {
            bail!(
                409,
                "Competition network policy is changing; reconnect after publication."
            );
        }
        Ok(())
    }

    fn schedule_audit(self: &Rc<Self>, job: &Job, started: &Rc<Started>) {
        let mut audits = self.audits.borrow_mut();
        if audits.contains_key(&job.job_id) || self.applying(&job.event_id) {
            return;
        }
        if let Some(proof) = self.proofs.borrow_mut().get_mut(&job.job_id) {
            proof.attempted_at = self.platform.now();
        }
        let epoch = self.epoch(&job.event_id);
        let (engine, job, started) = (Rc::clone(self), job.clone(), Rc::clone(started));
        let job_id = job.job_id.clone();
        let audit = async move {
            let audited = engine.audit_unit(&job, &started.unit).await;
            // A policy change or another admission has replaced what was audited.
            let current =
                epoch == engine.epoch(&job.event_id) && engine.is_current(&job.job_id, &started);
            match audited {
                Ok(plan) if current => {
                    let now = engine.platform.now();
                    let proof = Proof {
                        started,
                        plan,
                        verified_at: now,
                        attempted_at: now,
                    };
                    engine.proofs.borrow_mut().insert(job.job_id.clone(), proof);
                }
                Err(fault) if current => {
                    engine.halt(&job, &started.unit, fault).await;
                }
                _ => {}
            }
            engine.audits.borrow_mut().remove(&job.job_id);
        };
        let audit = audit.boxed_local().shared();
        audits.insert(job_id, audit.clone());
        self.platform.spawn(audit.boxed_local());
    }

    async fn audit_unit(&self, job: &Job, unit: &ComposeUnit) -> Result<NetworkPlan> {
        let plan = self.guard_plan(job, unit)?.ok_or_else(missing)?;
        self.guard.audit(&plan).await?;
        Ok(plan)
    }

    /// The periodic sweep: retries unconfirmed halts and expires old proofs, without waiting for
    /// any audit it starts.
    pub(super) async fn audit_networks(self: &Rc<Self>) -> Result<()> {
        let unconfirmed: Vec<(Job, ComposeUnit)> = {
            let unconfirmed = self.unconfirmed.borrow();
            let entries = unconfirmed.values();
            entries
                .map(|entry| (entry.job.clone(), entry.unit.clone()))
                .collect()
        };
        for (job, unit) in unconfirmed {
            let retry = Fault::internal("Retrying unconfirmed competition shutdown.");
            drop(self.halt(&job, &unit, retry));
        }
        for job in self.jobs()? {
            // A refusal has already begun the halt, whose reason the ledger keeps.
            let _ = self.assert_running_guard(&job);
        }
        self.reconcile_vpn().await
    }

    pub(super) async fn drain_network_checks(&self) {
        loop {
            let audits: Vec<_> = self.audits.borrow().values().cloned().collect();
            let halts: Vec<_> = self
                .halts
                .borrow()
                .values()
                .map(|(_, halt)| halt.clone())
                .collect();
            if audits.is_empty() && halts.is_empty() {
                return;
            }
            futures_util::join!(join_all(audits), join_all(halts));
        }
    }

    /// Closes everything participants connect through. The environments keep running.
    pub(super) async fn close_transports(&self) -> Result<()> {
        if let Err(fault) = self.seal_vpn() {
            self.vpn_seal_failure.replace(Some(fault));
        }
        let open: Vec<String> = self.relays.borrow().keys().cloned().collect();
        for job_id in &open {
            self.revoke(job_id);
        }
        let closures: Vec<_> = self
            .relay_closures
            .borrow_mut()
            .drain()
            .map(|(_, closed)| closed)
            .collect();
        join_all(closures).await;
        let failure = self.vpn_seal_failure.borrow().clone();
        failure.map_or(Ok(()), Err)
    }
}

fn stopped_message(fault: &Fault) -> String {
    if is_isolation_required(fault) {
        return format!("{PINNED_ISOLATION_REFUSAL} The retained runtime was stopped.");
    }
    if is_network_overlap(fault) {
        return format!(
            "{fault} The runtime was stopped; remove the conflicting host route, then restart it."
        );
    }
    "Competition guard failed; runtime was stopped and requires verified recovery.".into()
}
