//! Faults that organizers send into the environments, and what became of them.

use std::ops::RangeInclusive;

use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Map, Number, Value, json};
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::browser;
use tenkacloud_ui::http::{Call, Pending, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Cell, Choice, Dialog, Field, Foot, Kind, Line, Loading, Notice, Panel, Row, Segments,
    Several, Status, Subtitle, Table, Tone,
};
use tenkacloud_ui::time::local;

use super::scoreboard::minute;
use super::use_watched;
use crate::invitations::Items;
use crate::model::{Event, JobStatus};
use crate::scores::{Standing, rank, standings};
use crate::source::{RENEW, Source};

/// How often the results of commands are read again.
const FOLLOW: u64 = 5_000;
const SHOWN: &str = "20";
/// A day.
const MINUTES: RangeInclusive<u32> = 1..=1440;
const TIMES: RangeInclusive<u32> = 1..=60;

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Catalog {
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    problem_id: String,
    disruption: Disruption,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Disruption {
    id: String,
    name: String,
    description: String,
    /// Why this server cannot cause it.
    unavailable_reason: Option<String>,
    parameters: Option<Value>,
    default_after_minutes: Option<f64>,
    #[serde(default)]
    triggers: Vec<Trigger>,
}

/// What causes it without an organizer.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Trigger {
    AfterDeploy { after_minutes: Number },
    TeamScoreAbove { threshold: Number },
    PhaseEntered { phase_name: String },
}

impl Trigger {
    fn text(&self, t: T) -> String {
        match self {
            Self::AfterDeploy { after_minutes } => t.fill(
                "disruptions.trigger_after_deploy",
                [("minutes", after_minutes.to_string())],
            ),
            Self::TeamScoreAbove { threshold } => t.fill(
                "disruptions.trigger_score_above",
                [("threshold", threshold.to_string())],
            ),
            Self::PhaseEntered { phase_name } => t.fill(
                "disruptions.trigger_phase_entered",
                [("phase", phase_name.clone())],
            ),
        }
    }
}

/// Something that was caused.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fired {
    disruption_id: String,
    fired_at: String,
    scope: String,
    target_team_ids: Vec<String>,
    scheduled_for: Option<String>,
    #[serde(default)]
    executions: Vec<Execution>,
}

/// What became of it in one environment.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Execution {
    team_id: String,
    tick: u32,
    status: String,
    reason: Option<String>,
}

/// Something that comes again and again.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recurring {
    request_id: String,
    disruption_id: String,
    scope: String,
    interval_minutes: u32,
    max_fires: u32,
    ends_at: String,
}

fn whole(text: &str, range: RangeInclusive<u32>) -> Option<u32> {
    let number = text.trim().parse().ok()?;
    range.contains(&number).then_some(number)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timing {
    Now,
    Later,
    Repeatedly,
}

/// What somebody filled in.
struct Wish {
    scope: String,
    teams: Vec<String>,
    count: String,
    timing: Timing,
    after: String,
    interval: String,
    times: String,
}

/// What of it cannot be meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wrong {
    Teams,
    Count,
    After,
    Interval,
}

impl Wish {
    fn body(&self, entry: &Entry, all: usize) -> Result<Value, Wrong> {
        let mut body = Map::new();
        let mut put = |name: &str, value: Value| drop(body.insert(name.into(), value));
        put("problemId", entry.problem_id.clone().into());
        put("disruptionId", entry.disruption.id.clone().into());
        put("scope", self.scope.clone().into());
        if let Some(parameters) = &entry.disruption.parameters {
            put("parameters", parameters.clone());
        }
        match &*self.scope {
            "team" if self.teams.is_empty() => return Err(Wrong::Teams),
            "team" => put("targetTeamIds", self.teams.clone().into()),
            "random-n" => {
                let most = u32::try_from(all).unwrap_or(u32::MAX);
                let count = whole(&self.count, 1..=most).ok_or(Wrong::Count)?;
                put("randomCount", count.into());
            }
            _ => {}
        }
        match self.timing {
            Timing::Now => {}
            Timing::Later => {
                let after = whole(&self.after, MINUTES).ok_or(Wrong::After)?;
                put("timing", "scheduled".into());
                put("afterMinutes", after.into());
            }
            Timing::Repeatedly => {
                let interval = whole(&self.interval, MINUTES).ok_or(Wrong::Interval)?;
                let times = whole(&self.times, TIMES).ok_or(Wrong::Interval)?;
                put("timing", "recurring".into());
                put("intervalMinutes", interval.into());
                put("maxFires", times.into());
            }
        }
        Ok(body.into())
    }
}

/// What the parts of this tab share.
#[derive(Clone, Copy)]
struct Shared {
    fired: Source<Items<Fired>>,
    recurring: Source<Items<Recurring>>,
    /// The one that somebody is about to cause.
    aimed: RwSignal<Option<Entry>>,
    accepted: RwSignal<bool>,
}

#[component]
fn Aim(entry: Entry, shared: Shared) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let teams = watched.of(|event| {
        let team = |team: &crate::model::Team| {
            let name = team.name().to_owned();
            (team.team_id.clone(), name, String::new())
        };
        event.teams.iter().map(team).collect::<Vec<_>>()
    });
    let scope = RwSignal::new("all".to_owned());
    let chosen = RwSignal::new(Vec::<String>::new());
    let count = RwSignal::new("1".to_owned());
    let timing = RwSignal::new(Timing::Now);
    // The form takes whole minutes only.
    let after = entry.disruption.default_after_minutes.unwrap_or(30.0);
    let after = RwSignal::new(after.ceil().to_string());
    let interval = RwSignal::new("5".to_owned());
    let times = RwSignal::new("5".to_owned());
    let about = entry.disruption.description.clone();
    let place = StoredValue::new(format!("{}/{}", entry.problem_id, entry.disruption.id));
    let body = Memo::new(move |_| {
        let wish = Wish {
            scope: scope.get(),
            teams: chosen.get(),
            count: count.get(),
            timing: timing.get(),
            after: after.get(),
            interval: interval.get(),
            times: times.get(),
        };
        wish.body(&entry, teams.with(Vec::len))
    });
    let is_wrong = move |wrong| Signal::derive(move || body.with(|body| *body == Err(wrong)));
    let wrong = move |wrong: Wrong| {
        let is_wrong = is_wrong(wrong);
        Signal::derive(move || {
            let count = [("count", teams.with(Vec::len).to_string())];
            is_wrong.get().then(|| match wrong {
                Wrong::Teams => String::new(),
                Wrong::Count => t.fill("disruptions.random_error", count),
                Wrong::After => t.text("disruptions.after_minutes_error"),
                Wrong::Interval => t.text("disruptions.recurring_error"),
            })
        })
    };
    let asked = StoredValue::new(Pending::default());
    let fired = shared.fired;
    let fire = move |()| {
        let Ok(mut body) = body.get_untracked() else {
            return;
        };
        let new = || format!("fire-{}", browser::random_hex(16));
        // After an answer that got lost, the same request must not count twice.
        let key =
            asked.try_update_value(|asked| place.with_value(|place| asked.key(place, &body, new)));
        let key = key.unwrap_or_default();
        body["requestId"] = key.clone().into();
        let call = path(["events", &watched.id(), "disruptions", "fire"]);
        let call = Call::post(call).json(body);
        fired.attempt(async move {
            fired.console.tell(call).await?;
            asked.try_update_value(|asked| asked.done(&key));
            shared.accepted.set(true);
            shared.aimed.set(None);
            shared.recurring.renew().await;
            Ok(())
        });
    };
    let scopes = Signal::derive(move || {
        let scope = |scope: &str| {
            (
                scope.to_owned(),
                t.text(&format!("disruptions.scope_{scope}")),
            )
        };
        ["all", "team", "random-n"].map(scope).to_vec()
    });
    let whom = move || match &*scope.get() {
        "team" => Some(
            view! {
                <Field label=t.at("disruptions.teams_label") group=true>
                    <Several
                        options=teams
                        chosen=chosen
                        empty=t.at("disruptions.teams_placeholder")
                    />
                </Field>
            }
            .into_any(),
        ),
        "random-n" => Some(
            view! {
                <Field
                    label=t.at("disruptions.random_label")
                    about=t.at("disruptions.random_description")
                    wrong=wrong(Wrong::Count)
                >
                    <Line text=count kind="number" wrong=is_wrong(Wrong::Count) />
                </Field>
            }
            .into_any(),
        ),
        _ => None,
    };
    let when = move || match timing.get() {
        Timing::Now => None,
        Timing::Later => Some(
            view! {
                <Field
                    label=t.at("disruptions.after_minutes_label")
                    about=t.at("disruptions.after_minutes_description")
                    wrong=wrong(Wrong::After)
                >
                    <Line text=after kind="number" wrong=is_wrong(Wrong::After) />
                </Field>
            }
            .into_any(),
        ),
        Timing::Repeatedly => Some(
            view! {
                <Field
                    label=t.at("disruptions.recurring_label")
                    about=t.at("disruptions.recurring_description")
                    wrong=wrong(Wrong::Interval)
                    group=true
                >
                    <div class="fields">
                        <Line
                            text=interval
                            kind="number"
                            label=t.text("disruptions.recurring_interval_label")
                            wrong=is_wrong(Wrong::Interval)
                        />
                        <Line
                            text=times
                            kind="number"
                            label=t.text("disruptions.recurring_maxfires_label")
                            wrong=is_wrong(Wrong::Interval)
                        />
                    </div>
                </Field>
            }
            .into_any(),
        ),
    };
    let timings = vec![
        (Timing::Now, t.text("disruptions.timing_immediate")),
        (Timing::Later, t.text("disruptions.timing_scheduled")),
        (Timing::Repeatedly, t.text("disruptions.timing_recurring")),
    ];
    view! {
        {fired.trouble()}
        <p>{about}</p>
        <Field
            label=t.at("disruptions.scope_label")
            about=t.at("disruptions.scope_description")
        >
            <Choice
                options=scopes
                chosen=scope
                choose=move |chosen| scope.set(chosen)
            />
        </Field>
        {whom}
        <Field
            label=t.at("disruptions.timing_label")
            about=t.at("disruptions.timing_description")
            group=true
        >
            <Segments
                label=t.at("disruptions.timing_label")
                choices=timings
                chosen=timing
                choose=move |chosen| timing.set(chosen)
            />
        </Field>
        {when}
        <Foot>
            <Button press=move |()| shared.aimed.set(None) off=fired.busy>
                {t.at("disruptions.cancel")}
            </Button>
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || fired.off().get() || body.with(Result::is_err))
                busy=fired.busy
                press=fire
            >
                {t.at("disruptions.confirm_fire")}
            </Button>
        </Foot>
    }
}

#[component]
fn Offered(shared: Shared) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let id = watched.id();
    let catalog = Source::<Catalog>::new(watched.console, None, move || {
        Call::get(path(["events", &id, "disruptions"]))
    });
    let row = move |entry: Entry| {
        let disruption = entry.disruption.clone();
        let reason = disruption.unavailable_reason;
        let is_offered = reason.is_none();
        let reason = reason.map(|reason| {
            let text = t.text(&format!("disruptions.unavailable_{reason}"));
            view! { <p class="bad small">{text}</p> }
        });
        let triggers = if disruption.triggers.is_empty() {
            let none = t.text("disruptions.trigger_manual_only");
            view! { <span class="faint small">{none}</span> }.into_any()
        } else {
            let line = |trigger: &Trigger| view! { <p class="small">{trigger.text(t)}</p> };
            disruption
                .triggers
                .iter()
                .map(line)
                .collect_view()
                .into_any()
        };
        let problem = entry.problem_id.clone();
        let aim = move |()| {
            shared.accepted.set(false);
            shared.aimed.set(Some(entry.clone()));
        };
        view! {
            <Row>
                <Cell>{disruption.name}</Cell>
                <Cell>
                    <code>{problem}</code>
                </Cell>
                <Cell wrap=true>
                    <p>{disruption.description}</p>
                    {reason}
                </Cell>
                <Cell>{triggers}</Cell>
                <Cell>
                    <Button
                        kind=Kind::Inline
                        off=Signal::derive(move || shared.fired.off().get() || !is_offered)
                        press=aim
                    >
                        {t.at("disruptions.fire_button")}
                    </Button>
                </Cell>
            </Row>
        }
    };
    let list = move || {
        let Some(entries) = catalog.value.get().map(|catalog| catalog.entries) else {
            let is_loading = catalog.error().is_none();
            return is_loading.then(|| view! { <Loading /> }).into_any();
        };
        let none = entries
            .is_empty()
            .then(|| t.text("disruptions.catalog_empty").into_any());
        let heads = [
            "disruptions.col_name",
            "disruptions.col_problem",
            "disruptions.col_description",
            "disruptions.col_auto_fire",
        ];
        let mut heads = heads.map(|key| t.text(key)).to_vec();
        heads.push(String::new());
        let rows = move || entries.clone().into_iter().map(row).collect_view();
        view! { <Table heads=heads rows=rows none=none /> }.into_any()
    };
    view! {
        {catalog.trouble()}
        {list}
    }
}

/// How a team is doing, to decide when a fault is fair.
#[derive(Clone, Debug, PartialEq)]
struct State {
    standing: Standing,
    all: usize,
    running: usize,
    failed: usize,
    starting: usize,
    /// Whether the last check was good, what it was, and when.
    latest: Option<(bool, String, Option<i64>)>,
}

fn states(event: &Event) -> Vec<State> {
    let scores = event.score_events_by_team.as_deref().unwrap_or_default();
    let state = |standing: Standing| {
        let team = &standing.team_id;
        let jobs = || event.jobs().filter(|job| job.team_id == *team);
        let count = |of: fn(JobStatus) -> bool| jobs().filter(|job| of(job.status)).count();
        let scores = scores.iter().find(|scores| scores.team_id == *team);
        let latest = scores.and_then(|scores| scores.events.last()).map(|last| {
            let at = parse_date(&last.occurred_at);
            (last.result == "ok", last.source.clone(), at)
        });
        State {
            all: jobs().count(),
            running: count(|status| status == JobStatus::Complete),
            failed: count(JobStatus::failed),
            starting: count(|status| matches!(status, JobStatus::Pending | JobStatus::InProgress)),
            latest,
            standing,
        }
    };
    let teams = standings(event).into_iter().flat_map(|(_, teams)| teams);
    teams.map(state).collect()
}

/// How often a team was hit, and the last time.
fn hits(fired: &[Fired], team: &str) -> (usize, Option<i64>) {
    let hit = |fired: &&Fired| fired.target_team_ids.iter().any(|other| other == team);
    let hits = || fired.iter().filter(hit);
    let last = hits().filter_map(|fired| parse_date(&fired.fired_at)).max();
    (hits().count(), last)
}

#[component]
fn TeamStates(fired: Source<Items<Fired>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let states = watched.of(states);
    let divided = watched.of(|event| event.divisions.is_some());
    let faint = move |key: &str| {
        let text = t.text(key);
        view! { <span class="faint">{text}</span> }.into_any()
    };
    let environments = move |state: &State| {
        let counted = |key, count: usize| t.fill(key, [("count", count.to_string())]);
        let (tone, text) = if state.all == 0 {
            return faint("disruptions.team_status_deploy_none");
        } else if state.failed > 0 {
            let text = counted("disruptions.team_status_deploy_failed", state.failed);
            (Tone::Bad, text)
        } else if state.starting > 0 {
            let text = counted("disruptions.team_status_deploy_progress", state.starting);
            (Tone::Info, text)
        } else {
            let counts = [
                ("complete", state.running.to_string()),
                ("total", state.all.to_string()),
            ];
            let text = t.fill("disruptions.team_status_deploy_up", counts);
            (Tone::Good, text)
        };
        view! {
            <Status tone=tone moving=tone == Tone::Info>
                {text}
            </Status>
        }
        .into_any()
    };
    let row = move |state: State| {
        let environments = environments(&state);
        let team = state.standing;
        let latest = match state.latest {
            Some((is_good, source, at)) => {
                let tone = if is_good { Tone::Good } else { Tone::Bad };
                view! {
                    <div class="row">
                        <Status tone=tone>{source}</Status>
                        <span class="faint small">{at.map(minute)}</span>
                    </div>
                }
                .into_any()
            }
            None => faint("disruptions.team_status_latest_none"),
        };
        let hit = fired.value.with(|fired| {
            let fired = fired.as_ref().map(|fired| &fired.items[..]);
            hits(fired.unwrap_or_default(), &team.team_id)
        });
        let hit = match hit {
            (0, _) => faint("disruptions.team_status_fired_none"),
            (count, last) => {
                let last = last.map_or_else(|| "—".into(), minute);
                let about = [("count", count.to_string()), ("time", last)];
                let text = t.fill("disruptions.team_status_fired_count", about);
                view! { <span>{text}</span> }.into_any()
            }
        };
        let division = divided.get().then(|| {
            let name = team.division.as_ref();
            let name = name.map(|name| t.text(&format!("divisions.name_{name}")));
            view! { <Cell>{name}</Cell> }
        });
        let solved = [("count", team.solved.to_string())];
        let solved = t.fill("disruptions.team_status_solved", solved);
        view! {
            <Row>
                <Cell>{rank(team.rank)}</Cell>
                {division}
                <Cell>
                    <code>{team.name}</code>
                </Cell>
                <Cell>
                    <div class="row">
                        <strong>{format!("{} pt", team.total)}</strong>
                        <span class="faint small">{solved}</span>
                    </div>
                </Cell>
                <Cell>{environments}</Cell>
                <Cell>{latest}</Cell>
                <Cell>{hit}</Cell>
            </Row>
        }
    };
    let table = move || {
        let none = states
            .with(Vec::is_empty)
            .then(|| t.text("disruptions.team_status_empty").into_any());
        let heads = [
            (true, "disruptions.team_status_col_rank"),
            (divided.get(), "divisions.col_division"),
            (true, "disruptions.team_status_col_team"),
            (true, "disruptions.team_status_col_score"),
            (true, "disruptions.team_status_col_deploy"),
            (true, "disruptions.team_status_col_latest"),
            (true, "disruptions.team_status_col_fired"),
        ];
        let heads = heads.into_iter().filter(|(shown, _)| *shown);
        let heads = heads.map(|(_, key)| t.text(key)).collect();
        let rows = move || states.get().into_iter().map(row).collect_view();
        view! { <Table heads=heads rows=rows none=none /> }
    };
    view! {
        <div class="stack s">
            <Subtitle
                text=t.at("disruptions.team_status_header")
                about=t.at("disruptions.team_status_description")
            />
            {table}
        </div>
    }
}

fn scope_name(t: T, scope: &str) -> String {
    t.text(&format!("disruptions.scope_{scope}"))
}

/// What comes again and again, until it is called off.
#[component]
fn Repeated(recurring: Source<Items<Recurring>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let stop = move |request: &str| {
        let place = [
            "events",
            &watched.id(),
            "disruptions",
            "recurring",
            request,
            "cancel",
        ];
        recurring.make(Call::post(path(place)).json(json!({})));
    };
    let row = move |row: Recurring| {
        let request = row.request_id;
        view! {
            <Row>
                <Cell>{row.disruption_id}</Cell>
                <Cell>{format!("{}m × {}", row.interval_minutes, row.max_fires)}</Cell>
                <Cell>{scope_name(t, &row.scope)}</Cell>
                <Cell>{local(&row.ends_at)}</Cell>
                <Cell>
                    <Button
                        kind=Kind::Inline
                        off=recurring.off()
                        press=move |()| stop(&request)
                    >
                        {t.at("disruptions.recurring_cancel")}
                    </Button>
                </Cell>
            </Row>
        }
    };
    let rows = Memo::new(move |_| {
        let rows = recurring.value.get().map(|rows| rows.items);
        rows.unwrap_or_default()
    });
    let table = move || {
        let count = rows.with(Vec::len);
        (count > 0).then(|| {
            let heads = [
                "disruptions.col_name",
                "disruptions.recurring_cadence",
                "disruptions.col_scope",
                "disruptions.recurring_ends_at",
            ];
            let mut heads = heads.map(|key| t.text(key)).to_vec();
            heads.push(String::new());
            let title = [("count", count.to_string())];
            let title = t.fill("disruptions.recurring_active_header", title);
            let rows = move || rows.get().into_iter().map(row).collect_view();
            view! {
                <div class="stack xs">
                    <Subtitle text=Signal::stored(title) />
                    <Table heads=heads rows=rows />
                </div>
            }
        })
    };
    view! {
        {recurring.trouble()}
        {table}
    }
}

#[component]
fn History(fired: Source<Items<Fired>>) -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let name = move |id: &str| {
        watched.event.with_untracked(|event| {
            let found = event.teams.iter().find(|team| team.team_id == id);
            found.map_or(id, |team| team.name()).to_owned()
        })
    };
    let execution = move |execution: Execution| {
        let status = t.text(&format!("disruptions.status_{}", execution.status));
        let line = format!(
            "{} · #{}: {status}",
            name(&execution.team_id),
            execution.tick
        );
        view! {
            <p>{line}</p>
            {execution.reason.map(|reason| view! { <p class="faint small">{reason}</p> })}
        }
    };
    let reading = RwSignal::new(false);
    let read = move |()| {
        reading.set(true);
        leptos::task::spawn_local(async move {
            fired.renew().await;
            reading.try_set(false);
        });
    };
    let row = move |fired: Fired| {
        let scheduled = fired.scheduled_for.map(|at| local(&at));
        view! {
            <Row>
                <Cell wrap=true>{fired.executions.into_iter().map(execution).collect_view()}</Cell>
                <Cell>{local(&fired.fired_at)}</Cell>
                <Cell>{fired.disruption_id}</Cell>
                <Cell>{scope_name(t, &fired.scope)}</Cell>
                <Cell>{fired.target_team_ids.len()}</Cell>
                <Cell>{scheduled.unwrap_or_else(|| "—".into())}</Cell>
            </Row>
        }
    };
    let list = move || {
        let fired = fired.value.get()?.items;
        let none = fired
            .is_empty()
            .then(|| t.text("disruptions.audit_empty").into_any());
        let heads = [
            "disruptions.execution_header",
            "disruptions.col_fired_at",
            "disruptions.col_name",
            "disruptions.col_scope",
            "disruptions.col_affected",
            "disruptions.col_scheduled_for",
        ];
        let rows = move || fired.clone().into_iter().map(row).collect_view();
        let heads = heads.map(|key| t.text(key)).to_vec();
        Some(view! { <Table heads=heads rows=rows none=none /> })
    };
    view! {
        <Subtitle text=t.at("disruptions.audit_header")>
            <Button busy=reading press=read>
                {t.at("disruptions.refresh")}
            </Button>
        </Subtitle>
        {list}
    }
}

#[component]
pub fn Disruptions() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let of = move |what: &'static str| {
        let id = watched.id();
        move || Call::get(path(["events", &id, "disruptions", what]))
    };
    let history = of("audit");
    let shared = Shared {
        fired: Source::new(watched.console, Some(FOLLOW), move || {
            history().query("limit", SHOWN)
        }),
        recurring: Source::new(watched.console, Some(RENEW), of("recurring")),
        aimed: RwSignal::new(None),
        accepted: RwSignal::new(false),
    };
    let accepted = move || {
        shared.accepted.get().then(|| {
            view! {
                <Notice tone=Tone::Good close=move |()| shared.accepted.set(false)>
                    {t.at("disruptions.accepted_flash")}
                </Notice>
            }
        })
    };
    let title = Signal::derive(move || {
        let name = shared.aimed.get().map(|entry| entry.disruption.name);
        let name = [("name", name.unwrap_or_default())];
        t.fill("disruptions.fire_modal_header", name)
    });
    let trouble = move || {
        shared
            .aimed
            .with(Option::is_none)
            .then(|| shared.fired.trouble())
    };
    view! {
        <Panel title=t.at("disruptions.header") about=t.at("disruptions.description")>
            {trouble}
            {accepted}
            <TeamStates fired=shared.fired />
            <Offered shared=shared />
            <Repeated recurring=shared.recurring />
            <History fired=shared.fired />
        </Panel>
        <Dialog
            title=title
            open=Signal::derive(move || shared.aimed.with(Option::is_some))
            close=move |()| {
                if !shared.fired.busy.get_untracked() {
                    shared.aimed.set(None);
                }
            }
        >
            {move || {
                let entry = shared.aimed.get()?;
                Some(view! { <Aim entry=entry shared=shared /> })
            }}
        </Dialog>
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::detail;
    use super::*;
    use crate::testing::event;

    fn entry(added: Value) -> Entry {
        let disruption = json!({ "id": "d1", "name": "Outage", "description": "Stops it." });
        let disruption = crate::testing::with(disruption, added);
        let entry = json!({ "problemId": "p1", "disruption": disruption });
        serde_json::from_value(entry).expect("an entry")
    }

    fn wish() -> Wish {
        Wish {
            scope: "all".into(),
            teams: Vec::new(),
            count: "3".into(),
            timing: Timing::Now,
            after: "30".into(),
            interval: "5".into(),
            times: "60".into(),
        }
    }

    #[test]
    fn asks_only_for_what_was_filled_in() {
        let entry = entry(json!({ "parameters": { "seconds": 5 } }));
        let expected = json!({
            "problemId": "p1", "disruptionId": "d1", "scope": "all",
            "parameters": { "seconds": 5 },
        });
        assert_eq!(wish().body(&entry, 2), Ok(expected));
        let body = |wish: Wish| wish.body(&entry, 2);
        let scope = |scope: &str| Wish {
            scope: scope.into(),
            ..wish()
        };
        assert_eq!(body(scope("team")), Err(Wrong::Teams));
        // There are only two teams.
        assert_eq!(body(scope("random-n")), Err(Wrong::Count));
        let two = Wish {
            count: "2".into(),
            ..scope("random-n")
        };
        assert_eq!(body(two).expect("a request")["randomCount"], 2);
        let timing = |timing| Wish { timing, ..wish() };
        let later = body(timing(Timing::Later)).expect("a request");
        assert_eq!(
            (&later["timing"], &later["afterMinutes"]),
            (&json!("scheduled"), &json!(30))
        );
        let repeated = body(timing(Timing::Repeatedly)).expect("a request");
        assert_eq!(
            (&repeated["intervalMinutes"], &repeated["maxFires"]),
            (&json!(5), &json!(60))
        );
        let too_often = Wish {
            times: "61".into(),
            ..timing(Timing::Repeatedly)
        };
        assert_eq!(body(too_often), Err(Wrong::Interval));
    }

    #[test]
    fn tells_what_causes_it() {
        crate::testing::screen(|shown| {
            let entry = entry(json!({ "triggers": [
                { "kind": "after-deploy", "afterMinutes": 5 },
                { "kind": "team-score-above", "threshold": 200 },
                { "kind": "phase-entered", "phaseName": "second" },
            ] }));
            let texts = entry.disruption.triggers.iter();
            let texts: Vec<_> = texts.map(|trigger| trigger.text(shown.t)).collect();
            assert_eq!(
                texts,
                [
                    "deploy 5 分後",
                    "チームスコア > 200",
                    "phase「second」進入時"
                ]
            );
        });
    }

    #[test]
    fn shows_how_each_team_is_doing() {
        let shown = json!({
            "scoreEventsByTeam": [{ "teamId": "t1", "teamName": "red", "events": [{
                "jobId": "j1", "problemId": "p1", "source": "probe", "result": "wrong",
                "points": -5, "occurredAt": "2026-01-01T10:00:00Z",
            }] }],
            "deploymentsByProblem": { "p1": [{ "jobId": "j1", "teamId": "t1", "status": "COMPLETE" }] },
        });
        let known = states(&event(shown.clone()));
        // The other team lost nothing.
        assert_eq!((known[0].all, &*known[1].standing.team_id), (0, "t1"));
        assert_eq!((known[1].all, known[1].running), (1, 1));
        let latest = known[1]
            .latest
            .as_ref()
            .map(|(good, source, _)| (*good, &**source));
        assert_eq!(latest, Some((false, "probe")));
        let fired = json!([{
            "disruptionId": "d1", "firedAt": "2026-01-01T10:05:00Z", "scope": "team",
            "targetTeamIds": ["t1"],
            "executions": [{ "teamId": "t1", "tick": 1, "status": "revert_due", "reason": "ok" }],
        }]);
        let fired: Vec<Fired> = serde_json::from_value(fired).expect("a fault");
        assert_eq!(hits(&fired, "t1").0, 1);
        assert_eq!(hits(&fired, "t2"), (0, None));
        detail(shown, |watched| {
            let source = Source::new(watched.console, None, || Call::get("audit"));
            source.value.set(Some(Items { items: fired }));
            let page = view! {
                <TeamStates fired=source />
                <History fired=source />
            };
            let page = page.to_html();
            assert!(page.contains("1/1 稼働") && page.contains("1 回"));
            assert!(page.contains("#1: 障害コマンド完了・復旧待ち"));
        });
    }
}
