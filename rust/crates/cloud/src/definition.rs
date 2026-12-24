//! The reviewed CloudFormation problems and their definitions, as events pin them.

use serde::Deserialize;
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::Num;
use tenkacloud_core::presentation::Hint;
use tenkacloud_core::score::Policy;

/// What the connected Simulator can run and open. AWS itself can run every problem.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// Signing services its native SDK sessions accept.
    pub services: Vec<String>,
    /// It reported a configured Battle VM runtime.
    pub battle: bool,
    /// It is AWS.
    pub amazon: bool,
}

pub(crate) struct Reviewed {
    pub problem_id: &'static str,
    /// Services participants call directly, beyond CloudFormation, STS and SSM.
    services: &'static [&'static str],
    /// Needs a real guest, probes and a terminal.
    pub battle: bool,
}

/// Extending this list requires a rehearsal of the unchanged problem on the Simulator, and a
/// review of its template's cost and blast radius.
pub(crate) const REVIEWED: [Reviewed; 3] = [
    Reviewed {
        problem_id: "hello-world",
        services: &[],
        battle: false,
    },
    Reviewed {
        problem_id: "hello-world-battle",
        services: &[],
        battle: true,
    },
    Reviewed {
        problem_id: "lambda-settings-viewer",
        services: &["lambda"],
        battle: false,
    },
];

impl Reviewed {
    pub fn supported(&self, features: &Features) -> bool {
        let served = |service: &&str| features.services.iter().any(|name| name == service);
        features.amazon || ((!self.battle || features.battle) && self.services.iter().all(served))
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

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum Scoring {
    #[serde(rename = "flag")]
    Flag {
        points: Num,
        wrong_answer_penalty: Num,
        hints: Vec<Hint>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    #[serde(rename = "uptime-flat")]
    UptimeFlat { points_per_success: Num },
}

/// A pinned definition, read back from an event or a job.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackDefinition {
    pub problem_id: String,
    pub template_body: String,
    pub cfn_parameters: Map<String, Value>,
    pub name: String,
    #[serde(default)]
    pub authors: Option<Value>,
    pub instructions: String,
    #[serde(default)]
    pub english: Option<Value>,
    #[serde(default)]
    pub score_floor: Option<Num>,
    /// The stack output holding the flag. Participants never see it through the host.
    #[serde(default)]
    flag_output_key: Option<String>,
    pub scoring: Scoring,
}

impl StackDefinition {
    pub fn parse(definition: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(definition)?;
        if matches!(parsed.scoring, Scoring::Flag { .. }) && parsed.flag_output_key.is_none() {
            fail!(
                "{}'s pinned definition names no flag output.",
                parsed.problem_id
            );
        }
        Ok(parsed)
    }
    /// `None` for a Battle, which has no flag.
    pub fn flag_key(&self) -> Option<&str> {
        match self.scoring {
            Scoring::Flag { .. } => self.flag_output_key.as_deref(),
            Scoring::UptimeFlat { .. } => None,
        }
    }
    pub fn policy(&self) -> Policy {
        Policy {
            problem_id: self.problem_id.clone(),
            floor: self.score_floor.map(|floor| floor.0),
        }
    }
}
