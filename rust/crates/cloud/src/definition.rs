//! The definitions of CloudFormation problems, as events pin them, and what they need.

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;

use crate::exercise::Exercise;

const MACHINE: &str = "AWS::EC2::Instance";

/// What the connected Simulator can run and open. AWS itself can run every problem.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// The types of resources that it can create.
    pub resources: Vec<String>,
    /// It runs virtual machines, in the process of this host.
    pub guests: bool,
    /// This host relays the pages that stacks on it serve.
    pub pages: bool,
    /// It is AWS.
    pub amazon: bool,
    /// Teams also deploy to other clouds, with connections of their own.
    pub other_clouds: bool,
}

/// A pinned stack, read back from an event or a job.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackDefinition {
    #[serde(flatten)]
    pub exercise: Exercise,
    pub template_body: String,
    pub cfn_parameters: Map<String, Value>,
    /// What the template of one of several targets takes. The parameters of the platform and of the
    /// problem are for all of them, and CloudFormation refuses one that a template does not declare.
    #[serde(default)]
    pub declared_parameters: Option<Vec<String>>,
    /// The stack output with the address of a page that the host relays, because participants
    /// cannot open it where the stack runs.
    #[serde(default)]
    pub web_output_key: Option<String>,
    /// Set for a Battle about the team's own server, whose address this output names.
    #[serde(default)]
    host_hint_output_key: Option<String>,
    /// What the template creates. Definitions of earlier versions do not say it.
    #[serde(default)]
    resource_types: Vec<String>,
}

impl StackDefinition {
    pub fn parse(definition: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(definition)?;
        parsed.exercise.check()?;
        Ok(parsed)
    }
    /// Whether the points of a Battle depend on a machine that this stack creates.
    pub fn is_about_a_machine(&self) -> bool {
        self.host_hint_output_key.is_some()
    }
    /// Why this host cannot run the problem, if so.
    pub fn lacks(&self, features: &Features) -> Option<String> {
        if features.amazon {
            return None;
        }
        let absent = |kind: &&String| !features.resources.contains(kind);
        let has_machine = self.resource_types.iter().any(|kind| kind == MACHINE);
        if features.resources.is_empty() && !self.resource_types.is_empty() {
            let reason = "this host has neither AWS nor a Simulator that says what it can create";
            return Some(reason.into());
        }
        if let Some(kind) = self.resource_types.iter().find(absent) {
            return Some(format!("the Simulator cannot create {kind}"));
        }
        if self.exercise.answer_keys().is_empty() && !self.is_about_a_machine() {
            return Some(format!(
                "only AWS can answer for its scoring ({})",
                self.exercise.kind()
            ));
        }
        if (has_machine || self.is_about_a_machine()) && !features.guests {
            let reason = "it needs a virtual machine, which the Simulator only has after tenkacloud simulator prepare";
            return Some(reason.into());
        }
        if self.web_output_key.is_some() && !features.pages {
            return Some("the page of its stack cannot be opened here".into());
        }
        None
    }
    /// The outputs without which nobody could play. Other Battles leave their addresses empty
    /// until the team has a service to register.
    pub fn required_outputs(&self) -> Vec<&str> {
        match &self.host_hint_output_key {
            Some(host) => vec![host, "InstanceId"],
            None => self.exercise.answer_keys(),
        }
    }
}
