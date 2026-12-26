//! Loopback transports of an environment whose services only internal networks reach.

use std::rc::Rc;

use futures_util::FutureExt;
use tenkacloud_core::engine::NetworkRetention;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::model::{Job, JobStatus};
use tenkacloud_network::{RelayBinding, RelayRequest, RelayTarget};

use super::Engine;
use crate::relay::LoopbackRelays;
use crate::unit::ComposeUnit;

/// The environment some relays belong to, for as long as it keeps them.
struct Owner {
    engine: Rc<Engine>,
    id: u64,
    job: Job,
    unit: ComposeUnit,
}

impl Owner {
    fn owned(&self) -> bool {
        let relays = self.engine.relays.borrow();
        relays
            .get(&self.job.job_id)
            .is_some_and(|(id, _)| *id == self.id)
    }

    /// The admitted unit, whose publications may have changed since the relays were opened.
    fn current_unit(&self) -> ComposeUnit {
        let started = self.engine.running(&self.job.job_id);
        started.map_or_else(|| self.unit.clone(), |started| started.unit.clone())
    }

    /// Before readiness nothing is running yet, and only the relays' owner uses them.
    fn admitted(&self) -> bool {
        self.owned()
            && (self.engine.running(&self.job.job_id).is_none()
                || self.engine.assert_running_guard(&self.job).is_ok())
    }

    async fn resolve(
        &self,
        binding: RelayBinding,
        expected: Option<RelayTarget>,
    ) -> Result<RelayTarget> {
        let (engine, event_id) = (&self.engine, &self.job.event_id);
        for _ in 0..3 {
            // A policy change itself waits for environments that are still being admitted.
            if engine.admissions.get(&self.job.job_id).is_none()
                && let Some(change) = engine.policy_changes.get(event_id)
            {
                change.wait().await;
            }
            if !self.owned() {
                fail!("Internal transport admission revoked.");
            }
            let epoch = engine.epoch(event_id);
            let unit = self.current_unit();
            let request = RelayRequest {
                project: unit.compose_project_name.clone(),
                binding: binding.clone(),
                plan: engine.guard_plan(&self.job, &unit)?,
            };
            let target = engine.guard.relay_target(&request, expected.as_ref()).await;
            // An answer about rules that are being replaced proves nothing either way.
            if epoch == engine.epoch(event_id) {
                return target;
            }
        }
        fail!("Internal transport policy did not stabilize.")
    }

    fn failed(&self, fault: Fault) {
        if !self.owned() {
            return;
        }
        let engine = &self.engine;
        if self.unit.isolated() {
            drop(engine.halt(&self.job, &self.current_unit(), fault));
            return;
        }
        engine.revoke(&self.job.job_id);
        let retained = self.unit.text().and_then(|unit| {
            let Some(ledger) = engine.ledger() else {
                return Ok(());
            };
            ledger.retain(&[NetworkRetention {
                job_id: self.job.job_id.clone(),
                unit,
                status: Some(JobStatus::Failed),
                error: Some(fault.to_string()),
            }])
        });
        if let Err(fault) = retained {
            engine.platform.log(&fault.to_string());
        }
    }
}

impl Engine {
    pub(super) async fn open_relays(
        self: &Rc<Self>,
        job: &Job,
        unit: &ComposeUnit,
        bindings: Vec<RelayBinding>,
    ) -> Result<()> {
        // The previous generation of this environment used the same ports.
        let closing = self.relay_closures.borrow_mut().remove(&job.job_id);
        if let Some(closing) = closing {
            closing.await;
        }
        if bindings.is_empty() {
            return Ok(());
        }
        let owner = Rc::new(Owner {
            engine: Rc::clone(self),
            id: self.next_id(),
            job: job.clone(),
            unit: unit.clone(),
        });
        let (resolver, admission) = (Rc::clone(&owner), Rc::clone(&owner));
        let id = owner.id;
        let relays = LoopbackRelays::new(
            Box::new(move |binding, expected| {
                let owner = Rc::clone(&resolver);
                async move { owner.resolve(binding, expected).await }.boxed_local()
            }),
            Box::new(move || admission.admitted()),
            Box::new(move |fault| owner.failed(fault)),
        );
        let opened = (id, Rc::clone(&relays));
        self.relays.borrow_mut().insert(job.job_id.clone(), opened);
        let listening = relays.listen(bindings).await;
        if listening.is_err() {
            self.revoke(&job.job_id);
        }
        listening
    }
}
