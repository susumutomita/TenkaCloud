//! What the server says about a team and its problems.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tenkacloud_ui::changes::Change;
use tenkacloud_ui::i18n::Locale;
use tenkacloud_ui::points::Points;

/// The English version of texts that are written in Japanese first.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Translated<T> {
    pub en: Option<T>,
}

fn english<T>(texts: &Option<Translated<T>>, locale: Locale) -> Option<&T> {
    texts.as_ref()?.en.as_ref().filter(|_| locale == Locale::En)
}

/// The text to show, unless nobody wrote one.
fn written(text: Option<&String>) -> Option<&String> {
    text.filter(|text| !text.trim().is_empty())
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamView {
    pub total_score: Points,
    pub team: Team,
    #[serde(default)]
    pub local_play: bool,
    #[serde(default)]
    pub local_play_finished: bool,
    #[serde(default)]
    pub local_play_ends_at: Option<String>,
    pub problems: Vec<Problem>,
    #[serde(default)]
    pub problem_catalog: Vec<Entry>,
    pub event_gate: Option<Gate>,
    pub progression: Option<Progression>,
    pub division: Option<DivisionView>,
}

impl TeamView {
    pub fn solo_win(&self) -> bool {
        self.local_play
            && self.local_play_finished
            && matches!(self.problems.as_slice(),[problem] if problem.cleared())
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub team_name: String,
    #[serde(default)]
    pub team_name_set_by_competitor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

/// Whether answers count at the moment.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Gate {
    Ok,
    #[serde(rename_all = "camelCase")]
    ScoringNotStarted {
        starts_at: Option<String>,
        #[serde(default)]
        held: bool,
    },
    ScoringEnded,
    ScoringLocked,
}

impl Gate {
    /// Why nobody gets into the environments, if so.
    pub fn closed(&self) -> Option<&'static str> {
        match self {
            Self::Ok => None,
            Self::ScoringNotStarted { .. } => Some("sso_credentials.closed_before"),
            Self::ScoringEnded => Some("sso_credentials.closed_after"),
            Self::ScoringLocked => Some("sso_credentials.closed_locked"),
        }
    }
}

/// One problem that has to be solved before the others open.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progression {
    pub gate_problem_id: String,
    pub gate_completed: bool,
    pub completion_bonus: i64,
    pub locked_problem_ids: Vec<String>,
}

impl Progression {
    pub fn locks(&self, problem: &str) -> bool {
        self.locked_problem_ids.iter().any(|id| id == problem)
    }

    /// Solving this problem opens others.
    pub fn opens_others(&self, problem: &str) -> bool {
        self.waits_for(problem) && !self.locked_problem_ids.is_empty()
    }

    pub fn has_bonus(&self, problem: &str) -> bool {
        self.waits_for(problem) && self.completion_bonus > 0
    }

    fn waits_for(&self, problem: &str) -> bool {
        self.gate_problem_id == problem && !self.gate_completed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Division {
    Human,
    Pair,
    Ai,
}

impl Division {
    pub fn name(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Pair => "pair",
            Self::Ai => "ai",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DivisionView {
    pub division: Division,
    pub actor: String,
    pub read_only: bool,
    pub agent_model: String,
    pub agent_budget: String,
    pub instruction: Option<Instruction>,
    #[serde(default)]
    pub recovery: Vec<Recovery>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instruction {
    pub sent_at: Option<String>,
    pub text: Option<String>,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    pub problem_id: String,
    pub verdict: String,
    pub healthy_minutes: u64,
    pub required_minutes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Deployment {
    Pending,
    ApprovalPending,
    InProgress,
    Complete,
    Failed,
    Deleting,
    Deleted,
    Expired,
    AutoDeleted,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub job_id: String,
    pub problem_id: String,
    pub runtime_kind: Option<String>,
    pub submission: Option<Submission>,
    #[serde(default)]
    pub coordination: bool,
    pub coordination_run_id: Option<String>,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub competition_network: bool,
    pub container_session: Option<ContainerSession>,
    pub authors: Option<Vec<Author>>,
    pub name: Option<String>,
    pub instructions: Option<String>,
    pub writeup: Option<String>,
    pub i18n: Option<Translated<ProblemTexts>>,
    pub region: Option<String>,
    pub aws_account_id: Option<String>,
    pub provider: Option<String>,
    pub access_capabilities: Option<Vec<String>>,
    pub console_kind: Option<String>,
    pub status: Deployment,
    /// Seconds since 1970.
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub stack_outputs: BTreeMap<String, String>,
    pub failure_reason: Option<String>,
    pub access_error: Option<String>,
    pub score: Points,
    pub last_scored_at: Option<String>,
    pub last_result: Option<String>,
    pub posture: Option<BTreeMap<String, bool>>,
    pub platform: Option<String>,
    pub scoring: Option<Scoring>,
    pub deploy_log: Option<DeployLog>,
    pub application_status: Option<ApplicationStatus>,
    pub attack_probe_status: Option<AttackProbes>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProblemTexts {
    pub name: Option<String>,
    pub instructions: Option<String>,
    pub writeup: Option<String>,
}

macro_rules! in_the_language {
    ($($field:ident),*) => {
        $(pub fn $field(&self, locale: Locale) -> Option<&String> {
            let english = english(&self.i18n, locale).and_then(|texts| texts.$field.as_ref());
            written(english).or_else(|| written(self.$field.as_ref()))
        })*
    };
}

impl Problem {
    in_the_language!(name, instructions, writeup);

    pub fn title(&self, locale: Locale) -> &str {
        self.name(locale).unwrap_or(&self.problem_id)
    }

    /// Something that is answered here without anything being deployed for it.
    pub fn is_submission(&self) -> bool {
        self.runtime_kind.as_deref() == Some("submission")
    }

    /// Whose cloud it runs in. `native` means that TenkaCloud runs it itself.
    pub fn provider(&self) -> &str {
        let native = ["coordination", "submission"].map(Some);
        if self.coordination || native.contains(&self.runtime_kind.as_deref()) {
            return "native";
        }
        written(self.provider.as_ref()).map_or("aws", |provider| provider)
    }

    /// Whether participants may open the console of AWS, or get keys for its commands.
    pub fn allows(&self, access: &str) -> bool {
        let listed = |listed: &Vec<String>| listed.iter().any(|name| name == access);
        self.provider() == "aws" && self.access_capabilities.as_ref().is_none_or(listed)
    }

    /// Whether it is in an account at a cloud, and not on the computer of the host.
    pub fn in_cloud(&self) -> bool {
        !["native", "docker"].contains(&self.provider())
    }

    /// Whether the team can enter its account in AWS, on the screen or with commands.
    pub fn opens_aws(&self) -> bool {
        self.aws_account_id.is_some() && (self.allows("console") || self.allows("cli-credentials"))
    }

    /// Only move the terminal already available for a running AWS exercise.
    pub fn lab_terminal(&self) -> bool {
        self.terminal
            && self.provider() == "aws"
            && self.status == Deployment::Complete
            && self
                .container_session
                .as_ref()
                .is_none_or(|s| s.status == "running")
    }

    pub fn in_simulator(&self) -> bool {
        self.console_kind.as_deref() == Some("simulator")
    }

    fn can_be_tried(&self) -> bool {
        use Deployment::{Complete, InProgress, Pending};
        [Complete, InProgress, Pending].contains(&self.status) || self.container_session.is_some()
    }

    /// It is about answers, and not about keeping something running.
    fn has_answers(&self) -> bool {
        let answers = |scoring: &Scoring| !scoring.keeps_scoring();
        self.submission.is_some() || self.scoring.as_ref().is_some_and(answers)
    }

    /// Every answer was right. What is kept running never comes to this.
    pub fn cleared(&self) -> bool {
        match (&self.submission, &self.scoring) {
            (Some(submission), _) => submission.solved,
            (None, Some(scoring)) if scoring.kind == "flag" => scoring.flag_submitted,
            (None, Some(scoring)) if scoring.kind == "multi-flag" => {
                !scoring.flags.is_empty() && scoring.flags.iter().all(|flag| flag.solved)
            }
            _ => false,
        }
    }

    /// What it was worth, and what was lost of that on the way to the answer.
    pub fn account(&self) -> Option<(Points, Lost)> {
        let scoring = self.scoring.as_ref()?;
        let parts = scoring.flags.iter();
        let worth = (scoring.points).unwrap_or_else(|| parts.map(|flag| flag.points).sum());
        let parts = scoring.flags.iter().flat_map(|flag| &flag.hints);
        let opened = scoring
            .hints
            .iter()
            .chain(parts)
            .filter(|hint| hint.revealed);
        let hints: Points = opened.map(|hint| hint.penalty).sum();
        let wrong = worth + -hints + -self.score;
        Some((worth, Lost { wrong, hints }))
    }

    pub fn solved(&self) -> bool {
        if self.has_answers() {
            self.cleared()
        } else {
            self.score > 0
        }
    }

    pub fn waits_for_an_answer(&self) -> bool {
        self.can_be_tried() && !self.solved()
    }

    /// Whether it ends with the last answer. What is kept running is never finished.
    pub fn can_be_finished(&self) -> bool {
        !self.coordination && self.has_answers()
    }

    pub fn is_battle(&self, entry: Option<&Entry>) -> Option<bool> {
        match &self.scoring {
            Some(scoring) => Some(scoring.keeps_scoring()),
            None if self.is_submission() => Some(false),
            None => entry.map(|entry| entry.category == "Battle"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submission {
    pub edition: String,
    /// The data of the problem, as JSON.
    pub artifact: String,
    pub points: Points,
    pub solved: bool,
    pub kind: String,
    #[serde(default)]
    pub checks: Vec<String>,
}

impl Submission {
    pub fn is_report(&self) -> bool {
        self.kind == "self-report"
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerSession {
    pub status: String,
    pub error: Option<String>,
    pub diagnostic: Option<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Diagnostic {
    pub reference: String,
    pub operation: String,
}

/// `name` and, when there is a page about the person, its address.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Author {
    pub name: String,
    pub profile_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scoring {
    pub kind: String,
    pub points: Option<Points>,
    pub points_per_success: Option<Points>,
    pub points_all_ok: Option<Points>,
    pub points_per_attack: Option<Points>,
    #[serde(default)]
    pub hints: Vec<Hint>,
    #[serde(default)]
    pub flag_submitted: bool,
    #[serde(default)]
    pub flags: Vec<Flag>,
    pub hint_reveal: Option<String>,
}

impl Scoring {
    /// Points come as long as the services answer.
    pub fn keeps_scoring(&self) -> bool {
        !["flag", "multi-flag"].contains(&&*self.kind)
    }

    /// Hints can be opened in any order. Otherwise each one waits for those before it.
    pub fn any_order(&self) -> bool {
        self.hint_reveal.as_deref() == Some("flat")
    }
}

/// Points that a problem no longer gave.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lost {
    pub wrong: Points,
    pub hints: Points,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Flag {
    pub id: String,
    pub label: String,
    pub input: Option<String>,
    pub points: Points,
    pub solved: bool,
    pub writeup: Option<String>,
    #[serde(default)]
    pub hints: Vec<Hint>,
    pub i18n: Option<Translated<FlagTexts>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FlagTexts {
    pub label: Option<String>,
    pub writeup: Option<String>,
}

impl Flag {
    in_the_language!(writeup);

    pub fn label(&self, locale: Locale) -> &str {
        let english = english(&self.i18n, locale).and_then(|texts| texts.label.as_ref());
        written(english).unwrap_or(&self.label)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    pub id: String,
    pub penalty: Points,
    pub revealed: bool,
    pub revealed_at: Option<String>,
    pub content: Option<String>,
    pub i18n: Option<Translated<HintTexts>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HintTexts {
    pub content: Option<String>,
}

impl Hint {
    in_the_language!(content);
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DeployLog {
    pub cursor: String,
    #[serde(default)]
    pub entries: Vec<LogLine>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LogLine {
    pub id: String,
    pub timestamp: String,
    #[serde(default)]
    pub level: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationStatus {
    pub overall: String,
    pub healthy_count: u64,
    pub total_count: u64,
    pub checked_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttackProbes {
    pub checked_at: Option<String>,
    pub probes: Vec<AttackProbe>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AttackProbe {
    pub label: Option<String>,
    pub symptom: Option<String>,
    pub outcome: String,
    pub penalty: Points,
}

/// What the catalog says about a problem to those who play it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub difficulty: u64,
    #[serde(default)]
    pub short_description: String,
    #[serde(default)]
    pub estimated_duration: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub endpoints: Vec<serde_json::Value>,
    /// The parts of the screen that the problem brings along, with the address of their script.
    #[serde(default)]
    pub dashboard_slots: BTreeMap<String, String>,
    diagram: Option<Diagram>,
    /// What is told about a battle between teams.
    pub inter_team_coordination: Option<serde_json::Value>,
    pub authors: Option<Vec<Author>>,
    pub i18n: Option<Translated<EntryTexts>>,
    pub runtime: Option<EntryRuntime>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryTexts {
    pub name: Option<String>,
    pub short_description: Option<String>,
}

/// The addresses of a picture of the problem.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Diagram {
    ja: String,
    en: Option<String>,
}

impl Entry {
    pub fn diagram(&self, locale: Locale) -> Option<&str> {
        let diagram = self.diagram.as_ref()?;
        let english = diagram.en.as_ref().filter(|_| locale == Locale::En);
        Some(english.unwrap_or(&diagram.ja))
    }

    pub fn name(&self, locale: Locale) -> &str {
        let english = english(&self.i18n, locale).and_then(|texts| texts.name.as_ref());
        written(english).unwrap_or(&self.name)
    }

    pub fn about(&self, locale: Locale) -> &str {
        let english = english(&self.i18n, locale);
        let english = english.and_then(|texts| texts.short_description.as_ref());
        written(english).unwrap_or(&self.short_description)
    }

    pub fn provider(&self) -> &str {
        self.runtime
            .as_ref()
            .map_or("aws", |runtime| &runtime.provider)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct EntryRuntime {
    pub provider: String,
    pub engine: String,
}

/// A service of the team that is asked for points.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub slot: String,
    pub overridable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The output of the environment that has the address.
    #[serde(default, skip_serializing)]
    pub default_key: String,
    #[serde(default, skip_serializing)]
    pub default_output_empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scoring_target: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leaderboard {
    pub event_id: String,
    pub entries: Vec<Rank>,
    pub division: Option<Division>,
    #[serde(default)]
    pub other_divisions: Vec<DivisionRanks>,
    #[serde(default)]
    pub scoreboard_frozen: bool,
    pub ends_at: Option<String>,
}

impl Leaderboard {
    pub fn mine(&self) -> Option<&Rank> {
        self.entries.iter().find(|rank| rank.is_my_team)
    }

    /// The ranks of every division, one's own first.
    pub fn divisions(&self) -> Vec<(Division, &[Rank])> {
        let mine = self.division.map(|division| (division, &*self.entries));
        let others = self.other_divisions.iter();
        let others = others.map(|other| (other.division, &*other.entries));
        mine.into_iter().chain(others).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DivisionRanks {
    pub division: Division,
    pub entries: Vec<Rank>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rank {
    pub rank: u64,
    pub team_id: String,
    pub team_name: String,
    pub score: Points,
    pub completed_problems: u64,
    pub total_problems: u64,
    pub is_my_team: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScoreEvents {
    /// The last one first.
    pub entries: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamTimeline {
    pub team_id: String,
    pub team_name: String,
    pub is_my_team: bool,
    /// The first one first.
    pub events: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timelines {
    pub teams: Vec<TeamTimeline>,
    pub division: Option<Division>,
    #[serde(default)]
    pub other_divisions: Vec<DivisionTimelines>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DivisionTimelines {
    pub division: Division,
    pub teams: Vec<TeamTimeline>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct News {
    pub event_id: String,
    pub items: Vec<NewsItem>,
    pub event: Option<Course>,
}

impl News {
    /// Whether the event started, ended or was changed since `before`, so that a page from then is
    /// not true any more.
    pub fn is_other_than(&self, before: &Self) -> bool {
        self.event_id == before.event_id && self.event != before.event
    }
}

/// How the event stands.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    status: String,
    starts_at: Option<String>,
    ends_at: Option<String>,
    scoring_locked: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsItem {
    pub notification_id: String,
    pub title: String,
    pub body: String,
    pub severity: String,
    pub occurred_at: String,
}
