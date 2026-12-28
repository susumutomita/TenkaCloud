//! What a Battle's endpoints earn in one minute: the probes its scoring declares, and the rules
//! that judge their answers. Nothing here reads or writes the store.

use std::collections::{BTreeMap, HashSet};

use futures_util::future::{join_all, try_join, try_join3};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use crate::cloud::{EndpointSlot, join_url, resolve_default_url};
use crate::clouds::Outputs;
use crate::disruption_catalog::{Phase, current_phase, declared_phases};
use crate::engine::{Probe, ProbeOptions, ProbeResult};
use crate::error::Result;
use crate::js::{self, Num, insert_some};
use crate::model::{UptimeOverride, UptimeState};
use crate::pinned::Definition;
use crate::score::ATTACK;
use crate::{fail, object};

/// How many blocked attacks one minute may count, however far the counter jumped.
const BLOCKED_AT_ONCE: i64 = 100;
/// Hosting tiers whose address proves them, and the one that is left without such an address.
const MANAGED: [&str; 3] = ["lambda", "ecs", "apprunner"];
const UNMANAGED: &str = "ec2";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlatEndpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_key: Option<String>,
    pub path: String,
    pub expect_status: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_per_success: Option<Num>,
}

/// Points for every minute in which all endpoints answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlatScoring {
    pub endpoints: Vec<FlatEndpoint>,
    pub points_per_success: Num,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_penalty: Option<Num>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbedSlot {
    pub slot: String,
    pub path: String,
    pub expect_status: Vec<u16>,
}

/// A counter of attacks that the team's own defence turned away.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttackBlocked {
    pub slot: String,
    pub path: String,
    pub points_per_block: Num,
}

/// An attack the host itself sends every minute.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttackProbe {
    pub slot: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Answers which show that the attack landed.
    pub vulnerable_status: Vec<u16>,
    pub penalty: Num,
    /// What the problem lets participants read about it. Its slot and path are never shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symptom: Option<String>,
}

/// Points while everything answers, less those of the attacks that still land.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiScoring {
    pub probed_slots: Vec<ProbedSlot>,
    pub points_all_ok: Num,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_penalty: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_blocked: Option<AttackBlocked>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attack_probes: Vec<AttackProbe>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhasedPaths {
    pub meta_path: String,
    pub score_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformRule {
    pub points: Num,
    /// Instead of `points`, once a phase has degraded the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded_points: Option<Num>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponsePenalty {
    /// `responseTimeMs > N`.
    #[serde(rename = "if")]
    pub condition: String,
    pub points: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bonus {
    pub kind: String,
    pub points: Num,
    #[serde(default)]
    pub once: bool,
    #[serde(default)]
    pub platforms: Vec<String>,
}

/// Points for each slot by the platform that serves it, which phases of the Battle change.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhasedScoring {
    pub probe: PhasedPaths,
    pub platform_rules: BTreeMap<String, PlatformRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_penalty: Option<Num>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_penalties: Vec<ResponsePenalty>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bonuses: Vec<Bonus>,
}

/// Points for every attack that the team's stack counted since the last minute.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionScoring {
    /// The stack output with the count, or with the name of the SSM parameter that holds it.
    pub stats_output_key: String,
    pub points_per_attack: Num,
}

/// One address of a problem that runs in several places.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositeProbe {
    pub target_id: String,
    pub output_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expect_status: Vec<u16>,
}

/// Points for every minute in which all places of a problem answer over HTTPS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositeScoring {
    pub points_all_ok: Num,
    pub targets: Vec<CompositeProbe>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum UptimeScoring {
    #[serde(rename = "uptime-flat")]
    Flat(FlatScoring),
    #[serde(rename = "uptime-multi")]
    Multi(MultiScoring),
    #[serde(rename = "phased-polling")]
    Phased(PhasedScoring),
    #[serde(rename = "attack-detection")]
    Detection(DetectionScoring),
    #[serde(rename = "composite-probe")]
    Composite(CompositeScoring),
}

/// The scoring kinds that this host scores by itself every minute.
pub const UPTIME_KINDS: [&str; 5] = [
    "uptime-flat",
    "uptime-multi",
    "phased-polling",
    "attack-detection",
    "composite-probe",
];

impl UptimeScoring {
    /// Why these rules could never be scored as they are written, if they could not.
    pub fn defect(&self) -> Option<String> {
        let positive = |points: Num| points.0.is_finite() && points.0 > 0.0;
        match self {
            Self::Flat(flat) => {
                let named = |each: &FlatEndpoint| each.slot.is_some() || each.output_key.is_some();
                let judged = |each: &FlatEndpoint| named(each) && !each.expect_status.is_empty();
                (flat.endpoints.is_empty() || !flat.endpoints.iter().all(judged))
                    .then(|| "an endpoint names no address or no expected status".into())
                    .or_else(|| {
                        (!positive(flat.points_per_success))
                            .then(|| "pointsPerSuccess must be greater than zero".into())
                    })
            }
            Self::Multi(multi) => {
                let judged = |each: &ProbedSlot| !each.expect_status.is_empty();
                if multi.probed_slots.is_empty() || !multi.probed_slots.iter().all(judged) {
                    return Some("a probed slot names no expected status".into());
                }
                if !positive(multi.points_all_ok) {
                    return Some("pointsAllOk must be greater than zero".into());
                }
                let blocked = multi.attack_blocked.as_ref();
                if blocked.is_some_and(|each| !positive(each.points_per_block)) {
                    return Some("pointsPerBlock must be greater than zero".into());
                }
                multi.attack_probes.iter().find_map(AttackProbe::defect)
            }
            Self::Phased(phased) => {
                if phased.platform_rules.is_empty() {
                    return Some("no platform earns points".into());
                }
                let condition = |each: &&ResponsePenalty| slower_than(&each.condition).is_none();
                if let Some(penalty) = phased.response_penalties.iter().find(condition) {
                    return Some(format!("unknown condition {:?}", penalty.condition));
                }
                let known = |each: &&Bonus| BonusRule::of(&each.kind).is_none();
                let unknown = phased.bonuses.iter().find(known);
                unknown.map(|bonus| format!("unknown bonus {:?}", bonus.kind))
            }
            Self::Detection(detection) if detection.stats_output_key.is_empty() => {
                Some("statsOutputKey names no output".into())
            }
            Self::Detection(detection) => (!positive(detection.points_per_attack))
                .then(|| "pointsPerAttack must be greater than zero".into()),
            Self::Composite(composite) if composite.targets.is_empty() => {
                Some("it names no target to probe".into())
            }
            Self::Composite(composite) => (!positive(composite.points_all_ok))
                .then(|| "pointsAllOk must be greater than zero".into()),
        }
    }
}

impl AttackProbe {
    fn defect(&self) -> Option<String> {
        let method = self.method.as_deref();
        if !matches!(method, None | Some("GET" | "POST")) {
            return Some(format!("unknown attack method {method:?}"));
        }
        if method != Some("POST") && self.body.is_some() {
            return Some("an attack with GET cannot carry a body".into());
        }
        let sound = self.penalty.0.is_finite() && self.penalty.0 > 0.0;
        (!sound || self.vulnerable_status.is_empty())
            .then(|| "an attack names no penalty or no vulnerable status".into())
    }
}

/// The parts of an uptime-scored cloud problem the host's own scorer reads.
#[derive(Debug, Clone)]
pub struct UptimeDefinition {
    pub endpoints: Vec<EndpointSlot>,
    pub scoring: UptimeScoring,
    pub phases: Vec<Phase>,
    /// The team's own server is what this Battle is about: both of its addresses have to be
    /// registered, and the host checks the server itself. Divisions compare how it recovers.
    pub own_server: bool,
}

/// `None` for every definition other than an uptime-scored problem in a cloud.
pub fn uptime_definition(definition: &Definition) -> Result<Option<UptimeDefinition>> {
    let scoring = definition.member("scoring")?;
    let scored = scoring["kind"]
        .as_str()
        .is_some_and(|kind| UPTIME_KINDS.contains(&kind));
    let kind = definition.member("kind")?;
    if !matches!(kind.as_str(), Some("cloudformation" | "cloud")) || !scored {
        return Ok(None);
    }
    let parsed = UptimeDefinition {
        endpoints: Vec::deserialize(definition.member("endpoints")?)?,
        scoring: UptimeScoring::deserialize(scoring)?,
        phases: declared_phases(definition)?,
        own_server: definition.member("hostHintOutputKey")?.is_string(),
    };
    if let Some(defect) = parsed.scoring.defect() {
        fail!("Invalid pinned scoring: {defect}.");
    }
    Ok(Some(parsed))
}

/// One deployment in one minute.
pub struct Field<'a> {
    pub definition: &'a UptimeDefinition,
    pub outputs: &'a Outputs,
    pub overrides: &'a [UptimeOverride],
    /// What the scorer knows about this deployment. Empty after another one replaced it.
    pub state: &'a UptimeState,
    pub elapsed_minutes: f64,
    /// What the team's stack counts at the moment, where the rules ask for it.
    pub counter: Option<&'a str>,
    pub probe: &'a dyn Probe,
}

/// What the minute earned, and what is worth remembering of it.
#[derive(Debug, Default, PartialEq)]
pub struct Round {
    /// Entries of the ledger: their source and points.
    pub entries: Vec<(&'static str, f64)>,
    /// Whether each service answered.
    pub health: Vec<(String, bool)>,
    pub attacks: Option<Vec<Value>>,
    pub attack_count: Option<i64>,
    pub posture: Option<Map<String, Value>>,
    pub platform: Option<String>,
    /// The bonuses that will not be paid again.
    pub awarded: Vec<String>,
}

impl Round {
    pub fn healthy(&self) -> bool {
        self.health.iter().all(|(_, ok)| *ok)
    }
    pub fn points(&self) -> f64 {
        self.entries.iter().map(|(_, points)| points).sum()
    }
    fn earn(&mut self, source: &'static str, points: f64) {
        if points != 0.0 {
            self.entries.push((source, points));
        }
    }
    /// Takes points off what the services earned, whether they answered or not.
    pub fn deduct(&mut self, points: f64) {
        let mut entries = self.entries.iter_mut();
        match entries.find(|(source, _)| *source == "uptime") {
            Some((_, earned)) => *earned -= points,
            None => self.earn("uptime", -points),
        }
    }
}

impl Field<'_> {
    /// The minute's result; `None` while nothing is registered that could be scored.
    pub async fn round(&self) -> Result<Option<Round>> {
        match &self.definition.scoring {
            UptimeScoring::Flat(flat) => self.flat(flat).await,
            UptimeScoring::Multi(multi) => self.multi(multi).await,
            UptimeScoring::Phased(phased) => self.phased(phased).await,
            UptimeScoring::Detection(detection) => Ok(Some(self.detected(detection))),
            UptimeScoring::Composite(composite) => self.everywhere(composite).await.map(Some),
        }
    }

    /// A place that returned no address, or one without TLS, counts as down.
    async fn everywhere(&self, scoring: &CompositeScoring) -> Result<Round> {
        let places = scoring.targets.iter().map(|place| async move {
            let url = self.outputs.at(&place.target_id, &place.output_key);
            let secure = |url: &&str| Url::parse(url).is_ok_and(|url| url.scheme() == "https");
            let Some(base) = url.filter(secure) else {
                return Ok((place.target_id.clone(), false));
            };
            let url = place.path.as_ref().map(|path| join_url(base, path));
            let expected = match place.expect_status.as_slice() {
                [] => &[200],
                expected => expected,
            };
            let url = url.as_deref().unwrap_or(base);
            let ok = self.ask(url, expecting(expected)).await?.ok;
            Ok((place.target_id.clone(), ok))
        });
        let mut round = Round {
            health: join_all(places).await.into_iter().collect::<Result<_>>()?,
            ..Round::default()
        };
        match round.healthy() {
            true => round.earn("uptime", scoring.points_all_ok.0),
            false => self.mark_outage(&mut round),
        }
        Ok(round)
    }

    /// Whether the count could be read stands for the health of a problem without services.
    fn detected(&self, scoring: &DetectionScoring) -> Round {
        let counted = self.counted(self.counter, scoring.points_per_attack);
        let mut round = Round {
            health: vec![(scoring.stats_output_key.clone(), counted.is_some())],
            attack_count: counted.map(|(_, count)| count),
            ..Round::default()
        };
        round.earn("uptime", counted.map_or(0.0, |(points, _)| points));
        round
    }

    /// The points for what a counter gained since the last look at it, and its value.
    fn counted(&self, counter: Option<&str>, each: Num) -> Option<(f64, i64)> {
        let counter = counter.filter(|text| !js::trim(text).is_empty())?;
        let count = js::text_integer(counter).filter(|count| *count >= 0)?;
        // The first look only learns where the counter stands.
        let before = self.state.attack_count.unwrap_or(count);
        let gained = (count - before).clamp(0, BLOCKED_AT_ONCE);
        Some((gained as f64 * each.0, count))
    }

    fn output(&self, key: &str) -> Option<&str> {
        self.outputs.output(key).filter(|value| !value.is_empty())
    }

    /// Where the team serves a slot: its own registration, or else the output of its stack.
    fn base(&self, slot: &str) -> Option<String> {
        let mut overrides = self.overrides.iter();
        let registered =
            overrides.find(|entry| entry.slot == slot && !entry.override_url.is_empty());
        if let Some(entry) = registered {
            return Some(entry.override_url.clone());
        }
        let mut declared = self.definition.endpoints.iter();
        let default = &declared.find(|entry| entry.slot == slot)?.default;
        resolve_default_url(self.output(&default.key)?, default.append_path.as_deref())
    }

    /// An endpoint that could not be judged is reported and retried, never scored.
    async fn ask(&self, url: &str, options: ProbeOptions) -> Result<ProbeResult> {
        let mut answer = self.probe.probe(url, options).await;
        match answer.fault.take() {
            Some(fault) => Err(fault),
            None => Ok(answer),
        }
    }

    /// Services that stopped answering are marked once where no points tell of it.
    fn mark_outage(&self, round: &mut Round) {
        let answered = self.state.last_result.as_deref() == Some("ok");
        if answered && !round.healthy() {
            round.entries.push((ATTACK, 0.0));
        }
    }

    async fn flat(&self, scoring: &FlatScoring) -> Result<Option<Round>> {
        let target = |endpoint: &FlatEndpoint| {
            let (base, key) = match endpoint.slot.as_ref().filter(|slot| !slot.is_empty()) {
                Some(slot) => (self.base(slot)?, slot.clone()),
                None => {
                    let key = endpoint.output_key.as_ref()?;
                    (self.output(key)?.to_owned(), key.clone())
                }
            };
            let url = join_url(&base, &endpoint.path);
            Some((key, url, endpoint.expect_status.clone()))
        };
        let found: Vec<_> = scoring.endpoints.iter().map(target).collect();
        // Every address of the team's own server must exist before the first probe or point.
        if self.definition.own_server && found.iter().any(Option::is_none) {
            return Ok(None);
        }
        let targets = found.into_iter().flatten();
        let health = join_all(targets.map(|(key, url, expected)| async move {
            Ok((key, self.ask(&url, expecting(&expected)).await?.ok))
        }));
        let health = health.await.into_iter().collect::<Result<Vec<_>>>()?;
        if health.is_empty() {
            return Ok(None);
        }
        let mut round = Round {
            health,
            ..Round::default()
        };
        let points = match round.healthy() {
            true => scoring.points_per_success.0,
            false => scoring.failure_penalty.unwrap_or_default().0,
        };
        if self.definition.own_server {
            round.entries.push(("uptime", points));
        } else if points == 0.0 {
            self.mark_outage(&mut round);
        } else {
            round.earn("uptime", points);
        }
        Ok(Some(round))
    }

    async fn multi(&self, scoring: &MultiScoring) -> Result<Option<Round>> {
        let slots = scoring.probed_slots.iter().map(|each| async move {
            let Some(base) = self.base(&each.slot) else {
                return Ok((each.slot.clone(), None));
            };
            let url = join_url(&base, &each.path);
            let ok = self.ask(&url, expecting(&each.expect_status)).await?.ok;
            Ok((each.slot.clone(), Some(ok)))
        });
        let slots = join_all(slots).await.into_iter();
        let slots = slots.collect::<Result<Vec<_>>>()?;
        if slots.iter().all(|(_, ok)| ok.is_none()) {
            return Ok(None);
        }
        let answered = |(slot, ok): (String, Option<bool>)| (slot, ok == Some(true));
        let mut round = Round {
            health: slots.into_iter().map(answered).collect(),
            ..Round::default()
        };
        let standing = match round.healthy() {
            true => scoring.points_all_ok.0,
            false => scoring.failure_penalty.unwrap_or_default().0,
        };
        let attacks = scoring.attack_probes.iter().map(|each| self.attack(each));
        let attacks = async { join_all(attacks).await.into_iter().collect() };
        let blocked = self.blocked(scoring.attack_blocked.as_ref());
        let (blocked, attacks): (_, Vec<(f64, Value)>) = try_join(blocked, attacks).await?;
        if standing == 0.0 {
            self.mark_outage(&mut round);
        }
        round.earn(
            "uptime",
            standing + blocked.map_or(0.0, |(points, _)| points),
        );
        round.attack_count = blocked.map(|(_, count)| count);
        let penalty: f64 = attacks.iter().map(|(penalty, _)| penalty).sum();
        round.earn(ATTACK, -penalty);
        if !attacks.is_empty() {
            round.attacks = Some(attacks.into_iter().map(|(_, view)| view).collect());
        }
        Ok(Some(round))
    }

    /// The points lost to one attack, and what participants may read about it.
    async fn attack(&self, attack: &AttackProbe) -> Result<(f64, Value)> {
        let status = match self.base(&attack.slot) {
            None => None,
            Some(base) => {
                let posted = attack.method.as_deref() == Some("POST");
                let options = ProbeOptions {
                    post_body: posted.then(|| attack.body.clone().unwrap_or_default()),
                    ..ProbeOptions::default()
                };
                let url = join_url(&base, &attack.path);
                self.ask(&url, options).await?.status
            }
        };
        let landed = status.map(|status| attack.vulnerable_status.contains(&status));
        let outcome = match landed {
            Some(true) => "landed",
            Some(false) => "blocked",
            None => "skipped",
        };
        let mut view = object!({ "penalty": attack.penalty });
        insert_some(&mut view, "label", attack.label.clone());
        insert_some(&mut view, "symptom", attack.symptom.clone());
        view.insert("outcome".into(), outcome.into());
        let lost = if landed == Some(true) {
            attack.penalty.0
        } else {
            0.0
        };
        Ok((lost, Value::Object(view)))
    }

    /// The points for attacks blocked since the last look at the counter, and its value.
    async fn blocked(&self, scoring: Option<&AttackBlocked>) -> Result<Option<(f64, i64)>> {
        let Some((scoring, base)) = scoring.and_then(|each| Some((each, self.base(&each.slot)?)))
        else {
            return Ok(None);
        };
        let answer = self.ask(&join_url(&base, &scoring.path), reading()).await?;
        Ok(self.counted(answer.body.as_deref(), scoring.points_per_block))
    }

    async fn phased(&self, scoring: &PhasedScoring) -> Result<Option<Round>> {
        let phase = current_phase(&self.definition.phases, self.elapsed_minutes);
        let changed = phase.and_then(|phase| phase.score_path.as_deref());
        let score_path = changed.unwrap_or(&scoring.probe.score_path);
        let slots = self.definition.endpoints.iter();
        let slots = join_all(slots.map(|each| self.serving(&each.slot, scoring, score_path)));
        let slots = slots.await.into_iter().collect::<Result<Vec<_>>>()?;
        if slots.iter().all(|slot| !slot.registered) {
            return Ok(None);
        }
        let degraded = phase.map_or(&[][..], |phase| &phase.degraded);
        let mut round = Round::default();
        let points = slots.iter().map(|slot| slot.points(scoring, degraded));
        round.earn("uptime", points.sum());
        for bonus in &scoring.bonuses {
            let paid = bonus.once && self.state.bonus_awarded.contains(&bonus.kind);
            let earned = BonusRule::of(&bonus.kind)
                .is_some_and(|rule| rule.satisfied(&bonus.platforms, &slots));
            if paid || !earned {
                continue;
            }
            round.earn("uptime", bonus.points.0);
            if bonus.once {
                round.awarded.push(bonus.kind.clone());
            }
        }
        let mut posture = Map::new();
        for slot in &slots {
            posture.extend(slot.posture.clone());
        }
        round.posture = (!posture.is_empty()).then_some(posture);
        let platforms = slots
            .iter()
            .filter_map(|slot| slot.reported.as_ref().or(slot.platform.as_ref()));
        let platforms: HashSet<&String> = platforms.collect();
        let only = (platforms.len() == 1).then(|| platforms.into_iter().next());
        round.platform = only.flatten().cloned();
        round.health = slots
            .into_iter()
            .map(|slot| (slot.name, slot.answered))
            .collect();
        Ok(Some(round))
    }

    /// Asks one slot what it runs on, for its score and, where that is judged, for its posture.
    async fn serving(
        &self,
        slot: &str,
        scoring: &PhasedScoring,
        score_path: &str,
    ) -> Result<Serving> {
        let name = slot.to_owned();
        let Some(base) = self.base(slot) else {
            return Ok(Serving {
                name,
                ..Serving::default()
            });
        };
        let urls = (
            join_url(&base, &scoring.probe.meta_path),
            join_url(&base, score_path),
        );
        let posture = async {
            match &scoring.probe.posture_path {
                Some(path) => self.ask(&join_url(&base, path), reading()).await,
                None => Ok(ProbeResult::default()),
            }
        };
        let (meta, score, posture) = try_join3(
            self.ask(&urls.0, reading()),
            self.ask(&urls.1, ProbeOptions::default()),
            posture,
        )
        .await?;
        let described: Value = posture
            .body
            .and_then(|body| serde_json::from_str(&body).ok())
            .unwrap_or_default();
        let gates = described["posture"].as_object().into_iter().flatten();
        let gates = gates.filter(|(_, met)| met.is_boolean());
        Ok(Serving {
            name,
            registered: true,
            answered: score.ok,
            response_time_ms: score.response_time_ms,
            platform: verified_platform(meta.body.as_deref().and_then(claimed_platform), &base),
            reported: described["platform"].as_str().map(str::to_owned),
            posture: gates
                .map(|(gate, met)| (gate.clone(), met.clone()))
                .collect(),
        })
    }
}

fn expecting(statuses: &[u16]) -> ProbeOptions {
    ProbeOptions {
        expect_status: Some(statuses.to_vec()),
        ..ProbeOptions::default()
    }
}

fn reading() -> ProbeOptions {
    ProbeOptions {
        read_body: true,
        ..ProbeOptions::default()
    }
}

/// What one slot said about itself.
#[derive(Debug, Default)]
struct Serving {
    name: String,
    registered: bool,
    answered: bool,
    response_time_ms: u64,
    /// What it runs on, as far as its address does not contradict it.
    platform: Option<String>,
    /// The platform that its posture names.
    reported: Option<String>,
    posture: Map<String, Value>,
}

impl Serving {
    fn points(&self, scoring: &PhasedScoring, degraded: &[String]) -> f64 {
        if !self.registered {
            return 0.0;
        }
        let platform = self.platform.as_ref().filter(|_| self.answered);
        let rule = platform.and_then(|name| Some((name, scoring.platform_rules.get(name)?)));
        let Some((platform, rule)) = rule else {
            return scoring.failure_penalty.unwrap_or_default().0;
        };
        let lowered = rule.degraded_points.filter(|_| degraded.contains(platform));
        let slow = |penalty: &&ResponsePenalty| {
            slower_than(&penalty.condition).is_some_and(|limit| self.response_time_ms > limit)
        };
        let penalties = scoring.response_penalties.iter().filter(slow);
        lowered.unwrap_or(rule.points).0 + penalties.map(|penalty| penalty.points.0).sum::<f64>()
    }
}

/// The limit of a `responseTimeMs > N` condition.
fn slower_than(condition: &str) -> Option<u64> {
    let limit = condition.strip_prefix("responseTimeMs")?.trim_start();
    let limit = limit.strip_prefix('>')?.trim_start();
    let decimal = !limit.is_empty() && limit.bytes().all(|byte| byte.is_ascii_digit());
    limit.parse().ok().filter(|_| decimal)
}

/// `{ "platform": … }`, or a short plain answer.
fn claimed_platform(body: &str) -> Option<String> {
    let described: Option<Value> = serde_json::from_str(body).ok();
    if let Some(platform) = described
        .as_ref()
        .and_then(|value| value["platform"].as_str())
    {
        return Some(platform.to_owned());
    }
    let plain = js::trim(body);
    (!plain.is_empty() && js::length(plain) < 64).then(|| plain.to_owned())
}

/// How addresses of the managed services of AWS look: a part of the host, a domain of AWS at its
/// end, and the hosting tier.
const ADDRESSES: [(&str, &str, &str); 5] = [
    (".lambda-url.", ".on.aws", "lambda"),
    (".execute-api.", ".amazonaws.com", "lambda"),
    (".ecs.", ".on.aws", "ecs"),
    (".elb.", ".amazonaws.com", "ecs"),
    (".", ".awsapprunner.com", "apprunner"),
];

/// The hosting tier that only a managed service of AWS can have an address in.
fn managed_tier(base: &str) -> Option<&'static str> {
    let url = Url::parse(base).ok()?;
    let host = url.host_str()?.to_lowercase();
    let mut known = ADDRESSES.iter();
    let found = known.find(|(part, end, _)| host.contains(part) && host.ends_with(end));
    found.map(|(_, _, tier)| *tier)
}

/// What a service says it runs on, where a hosting tier has to agree with its address. Names
/// that are no hosting tier are the problem's own, and pass.
fn verified_platform(claimed: Option<String>, base: &str) -> Option<String> {
    let managed = claimed
        .as_deref()
        .is_some_and(|name| MANAGED.contains(&name));
    let tier = managed || claimed.as_deref().is_none_or(|name| name == UNMANAGED);
    match managed_tier(base).filter(|_| tier) {
        Some(proven) => Some(proven.to_owned()),
        None if managed => Some(UNMANAGED.to_owned()),
        None => claimed,
    }
}

#[derive(Clone, Copy)]
enum BonusRule {
    OnPlatforms,
    DistinctPlatforms,
}

impl BonusRule {
    fn of(kind: &str) -> Option<Self> {
        match kind {
            "all-slots-on-platforms" => Some(Self::OnPlatforms),
            "all-slots-distinct-platforms" => Some(Self::DistinctPlatforms),
            _ => None,
        }
    }
    fn satisfied(self, platforms: &[String], slots: &[Serving]) -> bool {
        let mut seen = HashSet::new();
        !slots.is_empty()
            && slots.iter().all(|slot| {
                let allowed = slot
                    .platform
                    .as_ref()
                    .filter(|name| platforms.contains(name));
                allowed.is_some_and(|name| seen.insert(name) || matches!(self, Self::OnPlatforms))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use async_trait::async_trait;
    use serde_json::json;

    use super::*;

    /// What answers at each address: its status, body and response time. The log keeps what the
    /// host posted where.
    #[derive(Default)]
    struct Internet {
        answers: HashMap<&'static str, (u16, &'static str, u64)>,
        posted: RefCell<Vec<(String, String)>>,
    }

    #[async_trait(?Send)]
    impl Probe for Internet {
        async fn probe(&self, url: &str, options: ProbeOptions) -> ProbeResult {
            if let Some(body) = options.post_body {
                self.posted.borrow_mut().push((url.to_owned(), body));
            }
            let Some((status, body, response_time_ms)) = self.answers.get(url).copied() else {
                return ProbeResult::default();
            };
            let expected = options.expect_status.unwrap_or_else(|| vec![200]);
            ProbeResult {
                ok: expected.contains(&status),
                status: Some(status),
                response_time_ms,
                body: options.read_body.then(|| body.to_owned()),
                fault: None,
            }
        }
    }

    fn internet(answers: &[(&'static str, (u16, &'static str))]) -> Internet {
        let answers = answers.iter();
        Internet {
            answers: answers
                .map(|(url, (status, body))| (*url, (*status, *body, 100)))
                .collect(),
            posted: RefCell::default(),
        }
    }

    fn battle(scoring: Value, slots: &[&str], phases: Value) -> UptimeDefinition {
        let slot = |slot: &&str| {
            json!({
                "slot": slot, "overridable": true,
                "default": { "from": "cfn-output", "key": "Base", "appendPath": slot },
            })
        };
        let definition = json!({
            "kind": "cloudformation",
            "endpoints": slots.iter().map(slot).collect::<Vec<_>>(),
            "scoring": scoring,
            "phases": phases,
        });
        uptime_definition(&definition.to_string().into())
            .expect("a sound definition")
            .expect("an uptime definition")
    }

    async fn play(
        definition: &UptimeDefinition,
        base: &str,
        internet: &Internet,
        state: &UptimeState,
        elapsed_minutes: f64,
    ) -> Option<Round> {
        let outputs = object!({ "Base": base }).into();
        let field = Field {
            definition,
            outputs: &outputs,
            overrides: &[],
            state,
            counter: None,
            elapsed_minutes,
            probe: internet,
        };
        field.round().await.expect("a judged round")
    }

    fn guarded() -> UptimeDefinition {
        let expected = [200];
        battle(
            json!({
                "kind": "uptime-multi",
                "probedSlots": [
                    { "slot": "web", "path": "/", "expectStatus": expected },
                    { "slot": "api", "path": "/status", "expectStatus": expected },
                ],
                "pointsAllOk": 100, "failurePenalty": 0,
                "attackBlocked": { "slot": "api", "path": "/blocked", "pointsPerBlock": 2 },
                "attackProbes": [
                    { "slot": "api", "path": "/login", "method": "POST", "body": "' OR 1",
                      "vulnerableStatus": expected, "penalty": 20, "label": "Sign-in" },
                    { "slot": "api", "path": "/backdoor", "vulnerableStatus": expected, "penalty": 5 },
                    { "slot": "gone", "path": "/", "vulnerableStatus": expected, "penalty": 7 },
                ],
            }),
            &["web", "api"],
            json!([]),
        )
    }

    #[tokio::test]
    async fn attacks_that_land_cost_points_even_while_everything_answers() {
        let definition = guarded();
        let mut state = UptimeState::default();
        assert_eq!(
            play(&definition, "", &internet(&[]), &state, 0.0).await,
            None
        );

        let base = "https://red.example";
        let mut answers = internet(&[
            ("https://red.example/web/", (200, "")),
            ("https://red.example/api/status", (200, "")),
            ("https://red.example/api/blocked", (200, " 40\n")),
            ("https://red.example/api/login", (200, "")),
            ("https://red.example/api/backdoor", (404, "")),
        ]);
        let round = play(&definition, base, &answers, &state, 0.0)
            .await
            .expect("scored");
        assert_eq!(round.entries, [("uptime", 100.0), (ATTACK, -20.0)]);
        assert!(round.healthy());
        assert_eq!(round.attack_count, Some(40));
        // Neither the slot nor the path of an attack is told.
        assert_eq!(
            json!(round.attacks),
            json!([
                { "penalty": 20, "label": "Sign-in", "outcome": "landed" },
                { "penalty": 5, "outcome": "blocked" },
                { "penalty": 7, "outcome": "skipped" },
            ])
        );
        let posted = answers.posted.take();
        let login = "https://red.example/api/login".to_owned();
        assert_eq!(posted, [(login, "' OR 1".to_owned())]);

        // The counter jumped far; one minute counts only so much of it.
        state.attack_count = round.attack_count;
        state.last_result = Some("ok".into());
        answers
            .answers
            .insert("https://red.example/api/blocked", (200, "9000", 1));
        answers
            .answers
            .insert("https://red.example/api/login", (403, "", 1));
        let round = play(&definition, base, &answers, &state, 1.0)
            .await
            .expect("scored");
        assert_eq!(round.entries, [("uptime", 300.0)]);

        // An outage without a penalty is marked when it begins, and only then.
        answers.answers = HashMap::from([("https://red.example/web/", (200, "", 1))]);
        let round = play(&definition, base, &answers, &state, 2.0)
            .await
            .expect("scored");
        assert_eq!(round.entries, [(ATTACK, 0.0)]);
        assert_eq!(round.health, [("web".into(), true), ("api".into(), false)]);
        assert_eq!(round.attack_count, None);
        state.last_result = Some("fail".into());
        let round = play(&definition, base, &answers, &state, 3.0)
            .await
            .expect("scored");
        assert_eq!(round.entries, []);
    }

    fn migration() -> UptimeDefinition {
        battle(
            json!({
                "kind": "phased-polling", "intervalMinutes": 1,
                "probe": { "metaPath": "/meta", "scorePath": "/score", "posturePath": "/posture" },
                "platformRules": {
                    "ec2": { "points": 100, "degradedPoints": 10 },
                    "lambda": { "points": 1000 }, "production": { "points": 600 },
                },
                "failurePenalty": -100,
                "responsePenalties": [{ "if": "responseTimeMs > 1500", "points": -10 }],
                "bonuses": [{
                    "kind": "all-slots-on-platforms", "platforms": ["lambda", "production"],
                    "points": 5000, "once": true,
                }],
            }),
            &["users", "orders"],
            json!([
                { "name": "legacy", "afterMinutes": 90, "effect": {
                    "scorePathOverride": "/score?legacy=true", "switchPlatformToDegraded": ["ec2"],
                } },
                { "name": "degraded", "afterMinutes": 60,
                  "effect": { "switchPlatformToDegraded": ["ec2"] } },
            ]),
        )
    }

    #[tokio::test]
    async fn points_follow_the_platform_and_the_phase() {
        let definition = migration();
        let mut state = UptimeState::default();
        let base = "http://ec2.example";
        // Whoever claims a managed service from another address stays where that address is.
        let mut answers = internet(&[
            (
                "http://ec2.example/users/meta",
                (200, r#"{"platform":"lambda"}"#),
            ),
            ("http://ec2.example/users/score", (200, "")),
            ("http://ec2.example/orders/meta", (200, "ec2\n")),
            ("http://ec2.example/orders/score", (200, "")),
            (
                "http://ec2.example/orders/posture",
                (200, r#"{"posture":{"waf":true,"n":1}}"#),
            ),
        ]);
        let slow = (200, "", 1501);
        for (minute, points) in [(0.0, 200.0), (59.9, 200.0), (60.0, 20.0), (90.0, -200.0)] {
            let round = play(&definition, base, &answers, &state, minute)
                .await
                .expect("scored");
            assert_eq!(round.entries, [("uptime", points)], "{minute}");
            assert_eq!(round.platform.as_deref(), Some("ec2"));
            assert_eq!(json!(round.posture), json!({ "waf": true }));
        }
        answers
            .answers
            .insert("http://ec2.example/users/score", slow);
        let round = play(&definition, base, &answers, &state, 0.0)
            .await
            .expect("scored");
        assert_eq!(round.points(), 190.0);

        let base = "https://x.lambda-url.us-east-1.on.aws";
        let answers = internet(&[
            (
                "https://x.lambda-url.us-east-1.on.aws/users/score",
                (200, ""),
            ),
            (
                "https://x.lambda-url.us-east-1.on.aws/orders/score",
                (200, ""),
            ),
            (
                "https://x.lambda-url.us-east-1.on.aws/orders/meta",
                (200, r#"{"platform":"production"}"#),
            ),
        ]);
        let round = play(&definition, base, &answers, &state, 5.0)
            .await
            .expect("scored");
        assert_eq!(round.entries, [("uptime", 1600.0), ("uptime", 5000.0)]);
        assert_eq!(round.awarded, ["all-slots-on-platforms"]);
        assert_eq!(round.platform, None);
        state.bonus_awarded = round.awarded;
        let round = play(&definition, base, &answers, &state, 6.0)
            .await
            .expect("scored");
        assert_eq!((round.points(), round.awarded.len()), (1600.0, 0));
    }

    #[test]
    fn a_hosting_tier_has_to_agree_with_the_address() {
        let (elb, runner) = (
            "http://a.elb.us-east-1.amazonaws.com",
            "https://a.awsapprunner.com",
        );
        let express = "https://a.ecs.us-east-1.on.aws";
        for (claimed, base, verified) in [
            (Some("ec2"), elb, Some("ecs")),
            (Some("ec2"), express, Some("ecs")),
            (
                None,
                "https://a.lambda-url.us-east-1.on.aws",
                Some("lambda"),
            ),
            (
                None,
                "https://a.execute-api.us-east-1.amazonaws.com/v1",
                Some("lambda"),
            ),
            (None, runner, Some("apprunner")),
            (
                Some("lambda"),
                "https://a.lambda-url.example.com",
                Some("ec2"),
            ),
            (
                Some("ecs"),
                "https://a.ecs.us-east-1.on.aws.example.com",
                Some("ec2"),
            ),
            (Some("ecs"), "http://1.2.3.4", Some("ec2")),
            (Some("posture-3"), elb, Some("posture-3")),
            (None, "http://1.2.3.4", None),
        ] {
            let found = verified_platform(claimed.map(str::to_owned), base);
            assert_eq!(found.as_deref(), verified, "{claimed:?} {base}");
        }
    }

    #[test]
    fn rules_that_could_never_be_scored_are_refused() {
        let kind = |scoring: Value| {
            let definition = json!({
                "kind": "cloudformation", "endpoints": [], "scoring": scoring,
            });
            uptime_definition(&definition.to_string().into())
        };
        let phased = |field: &str, value: Value| {
            let mut scoring = json!({
                "kind": "phased-polling", "probe": { "metaPath": "/", "scorePath": "/" },
                "platformRules": { "ec2": { "points": 1 } },
            });
            scoring[field] = value;
            kind(scoring)
        };
        assert!(phased("failurePenalty", json!(-1)).is_ok());
        for (field, value) in [
            ("platformRules", json!({})),
            (
                "responsePenalties",
                json!([{ "if": "status > 1", "points": -1 }]),
            ),
            ("bonuses", json!([{ "kind": "luck", "points": 1 }])),
        ] {
            assert!(phased(field, value).is_err(), "{field}");
        }
        let multi = json!({ "kind": "uptime-multi", "probedSlots": [], "pointsAllOk": 1 });
        assert!(kind(multi).is_err());
        assert!(kind(json!({ "kind": "flag" })).is_ok_and(|found| found.is_none()));
    }
}
