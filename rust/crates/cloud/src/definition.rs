//! The reviewed CloudFormation problems and their definitions, as events pin them.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::Num;
use tenkacloud_core::presentation::Hint;
use tenkacloud_core::score::Policy;
use tenkacloud_core::scoring::{DetectionScoring, FlatScoring, MultiScoring, PhasedScoring};

/// What the connected Simulator can run and open. AWS itself can run every problem.
#[derive(Debug, Clone, Default)]
pub struct Features {
    /// Signing services its native SDK sessions accept.
    pub services: Vec<String>,
    /// It reported a configured Battle VM runtime.
    pub battle: bool,
    /// This host relays the pages that stacks on it serve.
    pub pages: bool,
    /// It is AWS.
    pub amazon: bool,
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
        let served = |service: &&str| features.services.iter().any(|name| name == service);
        features.amazon
            || ((!self.battle || features.battle)
                && (self.page.is_none() || features.pages)
                && self.services.iter().all(served))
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
    /// One answer.
    #[serde(rename = "flag")]
    Flag {
        points: Num,
        wrong_answer_penalty: Num,
        hints: Vec<Hint>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    /// Several answers, each found and scored by itself.
    #[serde(rename = "multi-flag")]
    MultiFlag {
        flags: Vec<Flag>,
        #[serde(default)]
        hint_reveal: Option<String>,
    },
    #[serde(rename = "uptime-flat")]
    UptimeFlat(FlatScoring),
    #[serde(rename = "uptime-multi")]
    UptimeMulti(MultiScoring),
    #[serde(rename = "phased-polling")]
    PhasedPolling(PhasedScoring),
    #[serde(rename = "attack-detection")]
    AttackDetection(DetectionScoring),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    pub id: String,
    pub label: String,
    /// The stack output holding the answer. Participants never see it through the host.
    pub flag_output_key: String,
    pub points: Num,
    pub wrong_answer_penalty: Num,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<Hint>,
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
    /// The solution, which a team may read once it needs it no longer.
    #[serde(default)]
    pub writeup: Option<String>,
    #[serde(default)]
    pub score_floor: Option<Num>,
    /// The stack output holding the flag. Participants never see it through the host.
    #[serde(default)]
    flag_output_key: Option<String>,
    /// The stack output with the address of a page that the host relays, because participants
    /// cannot open it where the stack runs.
    #[serde(default)]
    pub web_output_key: Option<String>,
    /// Set for a Battle about the team's own server, whose address this output names.
    #[serde(default)]
    host_hint_output_key: Option<String>,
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
    /// The outputs which hold answers. A Battle has none.
    pub fn answer_keys(&self) -> Vec<&str> {
        match &self.scoring {
            Scoring::Flag { .. } => self.flag_output_key.iter().map(String::as_str).collect(),
            Scoring::MultiFlag { flags, .. } => {
                let keys = flags.iter().map(|flag| flag.flag_output_key.as_str());
                keys.collect()
            }
            _ => Vec::new(),
        }
    }
    /// The outputs without which nobody could play. Other Battles leave their addresses empty
    /// until the team has a service to register.
    pub fn required_outputs(&self) -> Vec<&str> {
        match &self.host_hint_output_key {
            Some(host) => vec![host, "InstanceId"],
            None => self.answer_keys(),
        }
    }
    pub fn hints(&self) -> Vec<&Hint> {
        match &self.scoring {
            Scoring::Flag { hints, .. } => hints.iter().collect(),
            Scoring::MultiFlag { flags, .. } => flags.iter().flat_map(|flag| &flag.hints).collect(),
            _ => Vec::new(),
        }
    }
    /// The answer that a hint is about, where a problem has several.
    pub fn flag_of(&self, hint_id: &str) -> Option<&str> {
        let Scoring::MultiFlag { flags, .. } = &self.scoring else {
            return None;
        };
        let helps = |flag: &&Flag| flag.hints.iter().any(|hint| hint.id == hint_id);
        flags.iter().find(helps).map(|flag| flag.id.as_str())
    }
    pub fn policy(&self) -> Policy {
        Policy {
            problem_id: self.problem_id.clone(),
            floor: self.score_floor.map(|floor| floor.0),
        }
    }
}
