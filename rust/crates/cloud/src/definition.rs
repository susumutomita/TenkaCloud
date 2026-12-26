//! The reviewed CloudFormation problems and their definitions, as events pin them.

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;

use crate::exercise::Exercise;

/// What the connected Simulator can run and open. AWS itself can run every problem.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// Signing services its native SDK sessions accept.
    pub services: Vec<String>,
    /// It runs virtual machines, in the process of this host.
    pub guests: bool,
    /// This host relays the pages that stacks on it serve.
    pub pages: bool,
    /// It is AWS.
    pub amazon: bool,
    /// Teams also deploy to other clouds, with connections of their own.
    pub other_clouds: bool,
}

pub(crate) struct Reviewed {
    pub problem_id: &'static str,
    /// Services participants call directly, beyond CloudFormation, STS and SSM.
    services: &'static [&'static str],
    /// Needs a real guest, probes and a terminal.
    pub battle: bool,
    /// The stack output with the address of the page that participants open.
    pub page: Option<&'static str>,
}

/// Extending this list requires a rehearsal of the unchanged problem on the Simulator, and a
/// review of its template's cost and blast radius.
pub(crate) const REVIEWED: [Reviewed; 4] = [
    Reviewed {
        problem_id: "hello-world",
        services: &[],
        battle: false,
        page: None,
    },
    Reviewed {
        problem_id: "hello-world-battle",
        services: &[],
        battle: true,
        page: None,
    },
    Reviewed {
        problem_id: "lambda-settings-viewer",
        services: &["lambda"],
        battle: false,
        page: None,
    },
    // One Python Lambda function behind one throttled API Gateway address, and two IAM roles. The
    // function reads one optional SSM parameter that only an organizer can create.
    Reviewed {
        problem_id: "kintone-aruaru",
        services: &[],
        battle: false,
        page: Some("PlayUrl"),
    },
];

impl Reviewed {
    pub fn supported(&self, features: &Features) -> bool {
        self.lacks(features).is_none()
    }

    /// Why this host cannot run the problem, if so.
    pub fn lacks(&self, features: &Features) -> Option<String> {
        if features.amazon {
            return None;
        }
        if self.battle && !features.guests {
            let reason = "it needs a virtual machine, which the Simulator only has after tenkacloud simulator prepare";
            return Some(reason.into());
        }
        if self.page.is_some() && !features.pages {
            return Some("the page of its stack cannot be opened here".into());
        }
        let served = |service: &&&str| features.services.iter().any(|name| name == **service);
        let absent = self.services.iter().find(|service| !served(service))?;
        Some(format!("the connected Simulator does not offer {absent}"))
    }
}

pub fn supported(problem_id: &str, features: &Features) -> bool {
    features.amazon
        || REVIEWED
            .iter()
            .any(|entry| entry.problem_id == problem_id && entry.supported(features))
}

pub fn is_battle(problem_id: &str) -> bool {
    REVIEWED
        .iter()
        .any(|entry| entry.problem_id == problem_id && entry.battle)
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
}

impl StackDefinition {
    pub fn parse(definition: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(definition)?;
        parsed.exercise.check()?;
        Ok(parsed)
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
