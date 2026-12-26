//! The runtime descriptor of an environment, `job.unit`. It is saved before anything it names can
//! exist, and is all that a later host needs to stop, resume or remove the environment.

use std::path::PathBuf;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::model::Job;

/// Stored field for field as every earlier host wrote it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ComposeUnit {
    pub problem_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i64>,
    /// The generated Compose file in this environment's private directory.
    pub compose_path: PathBuf,
    pub compose_project_name: String,
    pub secret_env: Vec<String>,
    /// Where relative build contexts and mounts of the original file start.
    pub project_directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remapped_compose_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_subnets: Option<IndexMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_request_ids: Option<Vec<String>>,
    /// Services a participant published; neither an address nor a port is ever taken from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_service_ids: Option<Vec<String>>,
    /// The routes of the environment's last publications. They are checked where they are used:
    /// one that cannot be read must not prevent the environment from being stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_network_routes: Option<Value>,
    /// Its containers write to copies of its own. An environment of an earlier host shares the
    /// catalog's directories, and keeps them until it is removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_mounts: bool,
    /// `down` once the containers are confirmed gone while the guard and files still remain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teardown: Option<String>,
}

impl ComposeUnit {
    pub fn parse(unit: &str) -> Result<Self> {
        Ok(serde_json::from_str(unit)?)
    }
    /// The unit a job retains, if any.
    pub fn of(job: &Job) -> Result<Option<Self>> {
        job.unit.as_deref().map(Self::parse).transpose()
    }
    pub fn text(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
    /// Whether it runs behind the competition network guard.
    pub fn isolated(&self) -> bool {
        self.isolation_version == Some(1)
    }
    /// Whether its containers are confirmed gone.
    pub fn removed(&self) -> bool {
        self.teardown.as_deref() == Some("down")
    }

    #[cfg(test)]
    pub fn sample(compose_path: &str) -> Self {
        Self {
            problem_id: "sample".into(),
            offset: Some(0),
            compose_path: compose_path.into(),
            compose_project_name: "tch-1".into(),
            secret_env: vec!["FLAG_SEED".into()],
            project_directory: "/problem/local".into(),
            remapped_compose_path: None,
            network_subnets: None,
            isolation_version: None,
            isolation_generation: None,
            egress_request_ids: None,
            published_service_ids: None,
            public_network_routes: None,
            own_mounts: false,
            teardown: None,
        }
    }
}
