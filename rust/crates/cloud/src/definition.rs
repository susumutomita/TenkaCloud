//! The definitions of CloudFormation problems, as events pin them, and what they need.

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_core::bail;
use tenkacloud_core::error::{Fault, Result, refuse_as};

use crate::exercise::Exercise;

const MACHINE: &str = "AWS::EC2::Instance";

/// What the connected Simulator can run and open. AWS itself can run every problem.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// The types of resources that it can create.
    pub resources: Vec<String>,
    /// The services that answer to a participant's own keys. Empty when it does not say.
    pub services: Vec<String>,
    /// It runs virtual machines.
    pub machines: bool,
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
    /// The services that participants may use with their own keys. Definitions of earlier versions
    /// do not say it.
    #[serde(default)]
    participant_services: Vec<String>,
}

fn without_machines() -> Fault {
    refuse_as(
        409,
        "it needs a virtual machine, which the Simulator only has with a guest bundle (--battle-bundle)",
        "machine",
    )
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
    /// Fails with what a host with these `features` lacks for the problem.
    pub fn runs_on(&self, features: &Features) -> Result<()> {
        if features.amazon {
            return Ok(());
        }
        // TenkaCloudSimulator does not list a machine and the network around it. That it has
        // machines says it.
        let along = |kind: &str| self.is_about_a_machine() && kind.starts_with("AWS::EC2::");
        let absent = |kind: &&String| !features.resources.contains(kind) && !along(kind);
        // Whoever has a machine works in it, and the host opens it. Their keys only tell more.
        let mute = |service: &&String| {
            !self.is_about_a_machine()
                && !features.services.is_empty()
                && !features.services.contains(service)
        };
        let has_machine = self.resource_types.iter().any(|kind| kind == MACHINE);
        if features.resources.is_empty() && !self.resource_types.is_empty() {
            bail!(409, "amazon" => "this host has neither AWS nor a Simulator that says what it can create");
        }
        if self.is_about_a_machine() && !features.machines {
            return Err(without_machines());
        }
        if let Some(kind) = self.resource_types.iter().find(absent) {
            bail!(409, "amazon" => "the Simulator cannot create {kind}");
        }
        if let Some(service) = self.participant_services.iter().find(mute) {
            bail!(409, "amazon" => "participants need {service}, which the Simulator does not offer them");
        }
        if self.exercise.answer_keys().is_empty() && !self.is_about_a_machine() {
            let kind = self.exercise.kind();
            bail!(409, "amazon" => "only AWS can answer for its scoring ({kind})");
        }
        if has_machine && !features.machines {
            return Err(without_machines());
        }
        if self.web_output_key.is_some() && !features.pages {
            bail!(409, "amazon" => "the page of its stack cannot be opened here");
        }
        Ok(())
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
