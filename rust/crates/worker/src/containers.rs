//! Exercises that need containers of this host's own. A shared service has none, and its catalog
//! offers no such problem.

use std::rc::Rc;

use async_trait::async_trait;
use serde_json::{Map, Value};
use tenkacloud_core::engine::{Retain, RuntimeEngine};
use tenkacloud_core::error::{Fault, Result, refuse, refuse_as};
use tenkacloud_core::model::{Context, EngineResult, Job, Problem};

pub struct NoContainers;

fn unavailable() -> Fault {
    refuse_as(
        409,
        "This service runs no containers. Host this problem with a local TenkaCloud.",
        "containers_unavailable",
    )
}

#[async_trait(?Send)]
impl RuntimeEngine for NoContainers {
    fn catalog(&self) -> Rc<Vec<Problem>> {
        Rc::default()
    }
    async fn start(&self, _job: &Job, _retain: Retain<'_>) -> Result<()> {
        Err(unavailable())
    }
    async fn recover(&self, _job: &Job) -> Result<()> {
        Err(unavailable())
    }
    async fn stop(&self, _job: &Job) -> Result<()> {
        Err(unavailable())
    }
    async fn pause(&self, _job: &Job) -> Result<()> {
        Err(unavailable())
    }
    async fn resume(&self, _job: &Job) -> Result<()> {
        Err(unavailable())
    }
    async fn view(&self, _context: &Context) -> Result<Map<String, Value>> {
        Err(unavailable())
    }
    async fn submit(&self, _context: &Context, _body: &Map<String, Value>) -> Result<EngineResult> {
        Err(refuse(404, "Unknown problem."))
    }
    async fn hint(
        &self,
        _context: &Context,
        _problem_id: &str,
        _hint_id: &str,
    ) -> Result<EngineResult> {
        Err(refuse(404, "Unknown hint."))
    }
    fn surface(&self, _job: &Job) -> Result<String> {
        Err(unavailable())
    }
}
