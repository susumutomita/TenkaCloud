//! What the event is now, and how far its environments are.

use leptos::prelude::*;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::path;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Cell, Confirm, External, Notice, Pairs, Panel, Row, Status as Mark, Subtitle,
    Table, Tone,
};
use tenkacloud_ui::router::Link;
use tenkacloud_ui::time::{ago, countdown, local, now};

use super::{Watched, phase_badge, use_watched};
use crate::events;
use crate::model::{Counts, Event, Job, JobStatus, Phase, RemainingStack, Status, Team, Teardown};
use crate::next::Action;

/// What comes next for the organizers before the start: how the texts of it begin, and the tab in
/// which it is done.
fn before_the_start(status: Status, is_scheduled: bool) -> (&'static str, &'static str) {
    match status {
        Status::Draft => ("draft", "schedule"),
        Status::Deploying => ("deploying", "teams"),
        _ if is_scheduled => ("waiting", "teams"),
        _ => ("ready", "schedule"),
    }
}

/// What comes next, and during the competition how long it has been running.
#[component]
fn PhaseNotice() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let starts = watched.of(Event::starts);
    let clock = browser::clock(1000);
    let running = move || {
        let passed = clock.get() - starts.get().unwrap_or_else(now);
        countdown(passed)
    };
    let next = watched.of(|event| {
        let starts = event.starts_at.clone();
        (before_the_start(event.status, starts.is_some()), starts)
    });
    let go = move |tab: &'static str| {
        let place = format!("/{}#tab={tab}", path(["events", &watched.id()]));
        view! { <Link to=place>{t.text(&format!("next_step.to_{tab}"))}</Link> }
    };
    move || match watched.phase.get() {
        Phase::Running => view! {
            <Notice tone=Tone::Good title=t.at("event_detail.phase_banner_live_header")>
                <p>{t.at("event_detail.phase_banner_live_body")}</p>
                <p class="big" role="timer">
                    {running}
                </p>
            </Notice>
        }
        .into_any(),
        phase if phase.is_over() => {
            let action = super::event_action(watched);
            let (billing, remaining) = watched.event.with(|event| {
                let remaining = event
                    .deployments_by_problem
                    .iter()
                    .filter(|(_, jobs)| {
                        jobs.iter().any(|job| {
                            job.retained_environment.unwrap_or(
                                job.remaining_stack.is_some() || job.status != JobStatus::Deleted,
                            )
                        })
                    })
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                (event.cloud_charges_possible == Some(true), remaining)
            });
            let (tone, key) = match action {
                Action::Clean => (Tone::Info, "next_step.over_body"),
                Action::Cleaning => (Tone::Info, "next_step.cleaning"),
                Action::Removed => (
                    Tone::Good,
                    if billing {
                        "next_step.removed_cloud"
                    } else {
                        "next_step.removed"
                    },
                ),
                Action::RetryCleanup | Action::InspectRemaining => {
                    (Tone::Warning, "next_step.remaining")
                }
                _ => (Tone::Warning, "next_step.unconfirmed"),
            };
            let pending = matches!(action, Action::RetryCleanup | Action::InspectRemaining);
            view!{
                <Notice tone=tone title=t.at("next_step.over_header")>
                    <p>{t.at(key)}</p>
                    {(pending && !remaining.is_empty()).then(||view!{<p>{remaining}</p>})}
                    {(billing && (pending || action==Action::Clean)).then(||view!{<p>{t.at("next_step.cloud_cost")}</p>})}
                    {pending.then(||go("operations"))}
                </Notice>
            }.into_any()
        }
        _ => {
            let ((name, tab), starts) = next.get();
            let at = [("at", starts.as_deref().map(local).unwrap_or_default())];
            view! {
                <Notice title=t.fill(&format!("next_step.{name}_header"), at)>
                    <details>
                        <summary>{t.at("event_create.more_settings")}</summary>
                        {go(tab)}
                    </details>
                </Notice>
            }
            .into_any()
        }
    }
}

#[component]
fn Summary() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let locked = watched.of(|event| (event.scoring_locked, event.scoring_locked_at.clone()));
    let teardown = watched.of(|event| event.teardown_status);
    let counts = watched.of(|event| (event.team_count, event.problems.len()));
    let created = watched.of(|event| event.created_at.clone());
    let lock = move || {
        let (is_locked, at) = locked.get();
        let since = at.map(|at| {
            let at = [("at", local(&at))];
            format!(" {}", t.fill("event_detail.scoring_locked_locked_at", at))
        });
        is_locked.then(|| {
            view! {
                <Notice tone=Tone::Warning title=t.at("event_detail.scoring_locked_header")>
                    <p>{t.at("event_detail.scoring_locked_body")} {since}</p>
                </Notice>
            }
        })
    };
    let status = move || {
        let locked = locked.get().0.then(|| {
            view! { <Badge tone=Tone::Bad>{t.text("event_detail.scoring_locked_badge")}</Badge> }
        });
        view! {
            <span class="row xxs">
                {phase_badge(t, watched.phase.get(), teardown.get())} {locked}
            </span>
        }
    };
    let since = move || {
        let created = created.get();
        let since = ago(Some(&created), now(), t.locale());
        view! { <span title=local(&created)>{since}</span> }
    };
    let facts = move || {
        vec![
            (t.text("event_detail.field_status"), status.into_any()),
            (
                t.text("event_detail.field_team_count"),
                (move || counts.get().0).into_any(),
            ),
            (
                t.text("event_detail.field_problem_count"),
                (move || counts.get().1).into_any(),
            ),
            (t.text("event_detail.field_created_at"), since.into_any()),
        ]
    };
    view! {
        <Panel title=t.at("event_detail.event_summary_header")>
            {lock} {move || view! { <Pairs items=facts() columns=4 apart=true /> }}
        </Panel>
    }
}

const STEPS: [&str; 5] = [
    "event_detail.phase_step_draft",
    "event_detail.phase_step_deploying",
    "event_detail.phase_step_ready_unscheduled",
    "event_detail.phase_step_in_competition",
    "event_detail.phase_step_ended",
];

fn step(phase: Phase) -> usize {
    match phase {
        Phase::Draft => 0,
        Phase::Deploying => 1,
        Phase::Ready => 2,
        Phase::Running => 3,
        Phase::Ended | Phase::Teardown | Phase::Archived => 4,
    }
}

/// The way of an event from its creation to its end.
#[component]
fn Way() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let here = Memo::new(move |_| step(watched.phase.get()));
    let item = move |(index, key): (usize, &'static str)| {
        let tone = move || match index.cmp(&here.get()) {
            std::cmp::Ordering::Less => Tone::Good,
            std::cmp::Ordering::Equal => Tone::Info,
            std::cmp::Ordering::Greater => Tone::Quiet,
        };
        let badge = move || {
            let text = format!("{}. {}", index + 1, t.text(key));
            view! { <Badge tone=tone()>{text}</Badge> }
        };
        view! {
            <li class="row" aria-current=move || (index == here.get()).then_some("step")>
                {(index > 0)
                    .then(|| {
                        view! {
                            <span class="faint small" aria-hidden="true">
                                "→"
                            </span>
                        }
                    })} {badge}
            </li>
        }
    };
    view! {
        <Panel
            title=t.at("event_detail.phase_header")
            about=t.at("event_detail.phase_description")
        >
            <ol class="row bare">{STEPS.into_iter().enumerate().map(item).collect_view()}</ol>
        </Panel>
    }
}

/// How far the environments are, for people.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Readiness {
    tone: Tone,
    moving: bool,
    says: &'static str,
    next: &'static str,
    failed: usize,
    running: usize,
    stopped: usize,
    all: usize,
}

impl Readiness {
    fn of(event: &Event, is_over: bool) -> Self {
        // Every team needs one for every problem, so what is missing counts as well.
        let jobs = event.problems.iter().flat_map(|problem| {
            let jobs = event.jobs_of(&problem.problem_id);
            let of = |id: &str| jobs.iter().find(|job| job.team_id == id);
            event.teams.iter().filter_map(move |team| of(&team.team_id))
        });
        let jobs: Vec<&Job> = jobs.collect();
        let is_settled = |job: &&&Job| job.operation.is_none();
        let count = |status: JobStatus| {
            let settled = jobs.iter().filter(is_settled);
            settled.filter(|job| job.status == status).count()
        };
        let (running, stopped) = (count(JobStatus::Complete), count(JobStatus::Stopped));
        let settled = jobs.iter().filter(is_settled).copied();
        let failed = Counts::of(settled).failed;
        let all = event.problems.len() * event.teams.len();
        let moving = jobs.iter().any(|job| job.is_moving());
        let (tone, says, next) = if is_over {
            (
                Tone::Quiet,
                "local_host.progress_ended",
                "local_host.progress_ended_hint",
            )
        } else if failed > 0 {
            (
                Tone::Bad,
                "local_host.progress_failed",
                "local_host.progress_check_hint",
            )
        } else if moving || event.status == Status::Deploying {
            (
                Tone::Info,
                "local_host.progress_preparing",
                "local_host.progress_preparing_hint",
            )
        } else if event.status == Status::Ready && all > 0 && running + stopped == all {
            let next = match event.starts_at {
                Some(_) => "local_host.progress_scheduled_hint",
                None => "local_host.progress_ready_hint",
            };
            (Tone::Good, "local_host.progress_ready", next)
        } else {
            let next = match event.status {
                Status::Draft => "local_host.progress_prepare_hint",
                _ => "local_host.progress_check_hint",
            };
            (Tone::Quiet, "local_host.progress_incomplete", next)
        };
        Self {
            tone,
            moving,
            says,
            next,
            failed,
            running,
            stopped,
            all,
        }
    }
}

fn readiness(watched: Watched) -> Memo<Readiness> {
    Memo::new(move |_| {
        let is_over = watched.phase.get().is_over();
        watched.event.with(|event| Readiness::of(event, is_over))
    })
}

/// How many environments are listed here. "Teams" has all of them.
const LISTED: usize = 10;

/// A stack in progress, failed or still recorded after teardown.
#[derive(Clone, Debug, PartialEq)]
struct Stack {
    team: String,
    account: Option<String>,
    problem: String,
    tone: Tone,
    state: String,
    console: Option<String>,
    remaining: Option<RemainingStack>,
    error: Option<String>,
}

fn stacks(event: &Event) -> Vec<Stack> {
    let each = event.deployments_by_problem.iter();
    let each = each.flat_map(|(problem, jobs)| jobs.iter().map(move |job| (problem, job)));
    let stacks = each
        .filter(|(_, job)| {
            let open = job.is_moving() || job.status == JobStatus::Failed;
            job.remaining_stack.is_some() || (open && job.console.is_some())
        })
        .map(|(problem, job)| {
            let team = event.teams.iter().find(|team| team.team_id == job.team_id);
            Stack {
                team: team.map_or(&*job.team_id, Team::name).to_owned(),
                account: job
                    .remaining_stack
                    .as_ref()
                    .map(|stack| stack.account_id.clone())
                    .or_else(|| team.and_then(|team| team.aws_account_id.clone())),
                problem: problem.clone(),
                tone: job.tone(),
                state: job.says(),
                console: job.console.clone(),
                remaining: job.remaining_stack.clone(),
                error: job.error.clone(),
            }
        });
    stacks.collect()
}

/// Show every remaining stack, including those without an AWS console link.
#[component]
fn Stacks() -> impl IntoView {
    let t = use_t();
    let stacks = use_watched().of(stacks);
    let row = move |stack: Stack| {
        let account = stack.account.map(|account| {
            view! {
                <div class="faint small">
                    <code>{account}</code>
                </div>
            }
        });
        view! {
            <Row>
                <Cell>{stack.team} {account}</Cell>
                <Cell>
                    <code>{stack.problem}</code>
                </Cell>
                <Cell>
                    <Mark tone=stack.tone moving={stack.tone == Tone::Info}>
                        {t.text(&stack.state)}
                    </Mark>
                    {stack.error.map(|error| view! { <div class="bad small">{error}</div> })}
                </Cell>
                <Cell>
                    {stack.remaining.map(|record| view! {
                        <div><code>{record.name}</code></div>
                        <div>{record.region}</div>
                        {record.id.map(|id| view! { <code class="small">{id}</code> })}
                    })}
                    {stack.console.map(|url| view! { <External to=url>{t.text("local_host.stacks_open")}</External> })}
                </Cell>
            </Row>
        }
    };
    let heads = [
        "local_host.env_col_team",
        "local_host.env_col_problem",
        "local_host.env_col_status",
        "local_host.env_col_aws",
    ];
    move || {
        let all = stacks.get();
        let remaining = all.iter().any(|stack| stack.remaining.is_some());
        let limit = if remaining { all.len() } else { LISTED };
        let more = all.len().saturating_sub(limit);
        (!all.is_empty()).then(|| {
            let listed: Vec<_> = all.into_iter().take(limit).collect();
            let mut heads = heads;
            let about = if remaining {
                heads[3] = "local_host.stack";
                "local_host.remaining_stacks"
            } else {
                "local_host.stacks_about"
            };
            view! {
                <p class="small">{t.text(about)}</p>
                <Table
                    heads=heads.map(|key| t.text(key)).to_vec()
                    rows=move || listed.iter().cloned().map(row).collect_view()
                />
                {(more > 0)
                    .then(|| {
                        let count = [("count", more.to_string())];
                        view! {
                            <p class="faint small">{t.fill("local_host.stacks_more", count)}</p>
                        }
                    })}
            }
        })
    }
}

#[component]
pub fn Progress() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let readiness = readiness(watched);
    let reading = RwSignal::new(false);
    let reload = move |()| {
        reading.set(true);
        leptos::task::spawn_local(async move {
            watched.renew().await;
            reading.try_set(false);
        });
    };
    let about = Signal::derive(move || {
        let ready = readiness.get();
        let counts = [
            ("prepared", (ready.running + ready.stopped).to_string()),
            ("total", ready.all.to_string()),
            ("running", ready.running.to_string()),
            ("stopped", ready.stopped.to_string()),
        ];
        t.fill("local_host.progress_counts", counts)
    });
    let actions = move || {
        view! {
            <Button
                icon=svg::REFRESH
                busy=reading
                label=t.text("event_detail.deploy_progress_reload_aria")
                press=reload
            >
                {t.at("event_detail.deploy_progress_reload")}
            </Button>
        }
    };
    let shown = move || {
        let ready = readiness.get();
        let turns = ready.tone == Tone::Info;
        view! {
            <Mark tone=ready.tone moving=turns>
                {t.fill(ready.says, [("failed", ready.failed.to_string())])}
            </Mark>
            <p class="small">{t.text(ready.next)}</p>
            {ready
                .moving
                .then(|| {
                    view! {
                        <p class="info small">
                            {t.text("event_detail.deploy_progress_auto_refresh_local")}
                        </p>
                    }
                })}
        }
    };
    view! {
        <Panel title=t.at("local_host.progress_header") about=about actions=actions>
            <div class="stack xs">{shown} <Stacks /></div>
        </Panel>
    }
}

#[component]
pub fn Overview() -> impl IntoView {
    let phase = use_watched().phase;
    let t = use_t();
    let elsewhere = use_watched().of(|event| {
        matches!(
            event.scoring_authority.as_deref(),
            Some("ctfd" | "external")
        )
    });
    let missing = use_watched().of(|event| event.external_capacity_shortfall.unwrap_or_default());
    let file = use_watched().of(|event| event.scoreboard_file.clone());
    view! {
        <PhaseNotice />
        {move || (missing.get()>0).then(||view! {
            <Notice tone=Tone::Warning>{t.fill("local_host.external_shortfall",[("count",missing.get().to_string())])}</Notice>
        })}
        {move || {
            elsewhere
                .get()
                .then(|| view! { <Notice>{t.at("local_host.ctfd_scoring_detail")}</Notice> })
        }}
        {move || (phase.get() == Phase::Running && !elsewhere.get()).then(|| view! { <super::Scoreboard /> })}
        {move || file.get().map(|contents|{
            let ready=contents["startsAt"].is_string() && contents["endsAt"].is_string();
            let save=move |()|browser::download("event.json","application/json",&contents.to_string());
            view!{<Notice>{t.at("local_host.scoreboard_file")} <Button off=Signal::derive(move || !ready) press=save>{t.at("local_host.download_scoreboard")}</Button></Notice>}
        })}
        <Summary />
        {move || (phase.get() != Phase::Running).then(|| view! { <Way /> })}
        <Progress />
    }
}

/// For when something went wrong.
#[component]
pub fn Operations() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let incomplete = watched.of(|event| {
        event.status == Status::Teardown && event.teardown_status == Some(Teardown::Incomplete)
    });
    let simulator = watched.of(|event| {
        let mut remaining = event
            .deployments_by_problem
            .values()
            .flatten()
            .filter(|job| job.status != JobStatus::Deleted || job.remaining_stack.is_some())
            .peekable();
        remaining.peek().is_some()
            && remaining.all(|job| {
                job.remaining_stack
                    .as_ref()
                    .is_some_and(|stack| stack.simulator)
            })
    });
    let warning = move |aws: &'static str, simulated: &'static str| {
        Signal::derive(move || t.text(if simulator.get() { simulated } else { aws }))
    };
    let local = !watched.console.config().organizations;
    let asking = RwSignal::new(false);
    let put_away = move |()| {
        asking.set(false);
        leptos::task::spawn_local(async move {
            watched.busy.set(Some("archive"));
            watched.failed.set(None);
            match events::archive(watched.console, &watched.id(), true).await {
                Ok(()) => watched.renew().await,
                Err(failure) => {
                    let name = watched.event.try_with_untracked(|event| event.name.clone());
                    let why = events::why_not_archived(t, &name.unwrap_or_default(), &failure);
                    watched.failed.try_set(Some(why));
                }
            }
            watched.busy.try_set(None);
        });
    };
    let rescue = move || {
        incomplete.get().then(|| {
            view! {
                <Notice tone=Tone::Warning title=t.at("event_detail.rescue_header")>
                    <p>{warning("event_detail.rescue_body", "event_detail.rescue_body_simulator")}</p>
                    <div>
                        <Button
                            off=watched.off()
                            busy=watched.is_busy("archive")
                            press=move |()| asking.set(true)
                        >
                            {t.at("event_detail.rescue_force_archive")}
                        </Button>
                    </div>
                </Notice>
                <Confirm
                    title=t.at("event_detail.modal_force_archive_header")
                    open=asking
                    action=t.at("event_detail.modal_force_archive_confirm_label")
                    off=watched.off()
                    act=put_away
                >
                    <p>{t.at("event_detail.modal_force_archive_body")}</p>
                    <Notice
                        tone=Tone::Warning
                        title=warning("event_detail.modal_force_archive_alert_header", "event_detail.modal_force_archive_alert_header_simulator")
                    >
                        {warning("event_detail.modal_force_archive_alert_body", "event_detail.modal_force_archive_alert_body_simulator")}
                    </Notice>
                </Confirm>
            }
        })
    };
    view! {
        <Subtitle text=t.at("event_detail.operations_header") />
        <Notice>{t.at("event_detail.operations_intro")}</Notice>
        {rescue}
        <Progress />
        {local
            .then(|| {
                view! {
                    <Notice title=t.at("local_host.cloud_only_header")>
                        {t.at("local_host.cloud_only_body")}
                    </Notice>
                }
            })}
    }
}

/// Whether points are given now.
pub fn scoring_badge(t: T, watched: Watched) -> impl IntoView {
    let locked = watched.of(|event| event.scoring_locked);
    let starts = watched.of(|event| event.starts().is_some());
    move || {
        let (tone, key) = match watched.phase.get() {
            _ if locked.get() => (Tone::Bad, "event_detail.scoring_badge_locked"),
            phase if phase.is_over() => (Tone::Quiet, "event_detail.scoring_badge_ended"),
            Phase::Running => (Tone::Good, "event_detail.scoring_badge_active"),
            _ if starts.get() => (Tone::Info, "event_detail.scoring_badge_scheduled"),
            _ => (Tone::Quiet, "event_detail.scoring_badge_not_started"),
        };
        view! { <Badge tone=tone>{t.text(key)}</Badge> }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::detail;
    use super::*;
    use crate::testing::event;

    fn ready(added: Value) -> Readiness {
        Readiness::of(&event(added), false)
    }

    #[test]
    fn counts_what_is_missing_as_not_ready() {
        let whole = ready(json!({}));
        assert_eq!(whole.says, "local_host.progress_ready");
        assert_eq!(whole.next, "local_host.progress_ready_hint");
        assert_eq!((whole.running, whole.stopped, whole.all), (2, 0, 2));
        let one = json!([{ "jobId": "j", "teamId": "t1", "status": "STOPPED" }]);
        let half = ready(json!({ "deploymentsByProblem": { "p1": one } }));
        assert_eq!(half.says, "local_host.progress_incomplete");
        assert_eq!((half.running, half.stopped), (0, 1));
        let begun = ready(json!({ "startsAt": "2026-01-01T00:00:00Z" }));
        assert_eq!(begun.next, "local_host.progress_scheduled_hint");
        let draft = ready(json!({ "status": "DRAFT", "deploymentsByProblem": {} }));
        assert_eq!(draft.next, "local_host.progress_prepare_hint");
        assert!(!draft.moving);
    }

    #[test]
    fn what_is_being_changed_is_neither_ready_nor_failed() {
        let jobs = json!([
            { "jobId": "a", "teamId": "t1", "status": "FAILED", "operation": "restart" },
            { "jobId": "b", "teamId": "t2", "status": "COMPLETE" },
        ]);
        let ready = ready(json!({ "deploymentsByProblem": { "p1": jobs } }));
        assert_eq!((ready.failed, ready.running, ready.moving), (0, 1, true));
        assert_eq!(ready.says, "local_host.progress_preparing");
    }

    #[test]
    fn cleanup_follows_live_event_records() {
        use super::super::{NextAction, event_action};
        detail(
            json!({"status":"ENDED","cloudChargesPossible":true}),
            |watched| {
                for (status, state, action) in [
                    ("ENDED", None, Action::Clean),
                    ("TEARDOWN", Some("in_progress"), Action::Cleaning),
                    ("TEARDOWN", Some("incomplete"), Action::RetryCleanup),
                    ("TEARDOWN", Some("in_progress"), Action::Cleaning),
                    ("TEARDOWN", Some("complete"), Action::Removed),
                    ("ARCHIVED", Some("complete"), Action::Removed),
                    ("ARCHIVED", Some("incomplete"), Action::InspectRemaining),
                    ("ARCHIVED", None, Action::Unconfirmed),
                ] {
                    for cost in [true, false] {
                        watched.event.update(|event| {
                            event.status = serde_json::from_value(json!(status)).unwrap();
                            event.teardown_status = serde_json::from_value(json!(state)).unwrap();
                            event.cloud_charges_possible = Some(cost);
                        });
                        assert_eq!(event_action(watched), action);
                        let html = view! {<PhaseNotice />}.to_html();
                        assert_eq!(
                            html.contains("料金"),
                            cost && !matches!(action, Action::Cleaning | Action::Unconfirmed)
                        );
                        assert_eq!(
                            html.contains("もうありません"),
                            cost && action == Action::Removed
                        );
                        assert_eq!(
                            html.contains("#tab=operations"),
                            matches!(action, Action::RetryCleanup | Action::InspectRemaining)
                        );
                        let buttons = view! {<NextAction />}.to_html();
                        assert_eq!(
                            buttons.contains(&watched.t.text("next_step.retry_cleanup")),
                            action == Action::RetryCleanup
                        );
                    }
                }
            },
        );
    }

    #[test]
    fn says_what_comes_next() {
        let next = |added: Value, texts: &[&str]| {
            detail(added, |_| {
                let page = view! { <Overview /> }.to_html();
                for text in texts {
                    assert!(page.contains(text), "{text}");
                }
            });
        };
        let empty = json!({ "status": "DRAFT", "deploymentsByProblem": {} });
        next(empty, &["次は: 問題の環境を用意する", "#tab=schedule"]);
        let begun = json!({ "status": "DEPLOYING" });
        next(begun, &["問題の環境を作っています", "#tab=teams"]);
        next(json!({}), &["次は: 競技を開始する", "#tab=schedule"]);
        let later = json!({ "startsAt": "2999-01-01T00:00:00Z" });
        next(later, &["2999", "に自動で始まります"]);
    }

    #[test]
    fn what_aws_does_is_seen_in_its_own_console() {
        let job = |id: &str, team: &str, status: &str, console: Option<&str>| json!({ "jobId": id, "teamId": team, "status": status, "console": console });
        let at = |jobs: Value| json!({ "deploymentsByProblem": { "p1": jobs } });
        let jobs = json!([
            job(
                "a",
                "t1",
                "IN_PROGRESS",
                Some("https://console.aws.amazon.com/one")
            ),
            job(
                "b",
                "t2",
                "FAILED",
                Some("https://console.aws.amazon.com/two")
            ),
        ]);
        detail(at(jobs), |_| {
            let page = view! { <Progress /> }.to_html();
            assert!(page.contains("amazon.com/one") && page.contains("amazon.com/two"));
            assert!(page.contains("Red") && page.contains("team-2"));
            assert!(page.contains("起動中") && page.contains("失敗"));
        });
        // What is ready, or runs elsewhere, needs no look into AWS.
        let jobs = json!([
            job(
                "a",
                "t1",
                "COMPLETE",
                Some("https://console.aws.amazon.com/one")
            ),
            job("b", "t2", "IN_PROGRESS", None),
        ]);
        detail(at(jobs), |_| {
            assert!(!view! { <Progress /> }.to_html().contains("CloudFormation"));
        });
        let many: Vec<_> = (0..12)
            .map(|_| {
                job(
                    "a",
                    "t1",
                    "PENDING",
                    Some("https://console.aws.amazon.com/"),
                )
            })
            .collect();
        detail(at(json!(many)), |_| {
            assert!(view! { <Progress /> }.to_html().contains("ほか 2 件"));
        });
    }

    #[test]
    fn shows_remaining_stacks_and_only_warns_about_charges_where_applicable() {
        use tenkacloud_ui::i18n::Locale;
        for simulator in [true, false] {
            let mut event = json!({
                "status": "TEARDOWN", "teardownStatus": "incomplete",
                "deploymentsByProblem": {"p1": [{
                    "jobId":"j", "teamId":"t1", "status":"FAILED", "error":"DeleteStack failed",
                    "remainingStack":{"name":"left-over","region":"us-east-1","accountId":"012345678901","simulator":simulator}
                }]}
            });
            detail(event.clone(), |watched| {
                for (locale, action, free, aws) in [
                    (
                        Locale::Ja,
                        "強制的にアーカイブ",
                        "料金もかかりません",
                        "CloudFormation",
                    ),
                    (
                        Locale::En,
                        "Archive anyway",
                        "no AWS charges",
                        "CloudFormation",
                    ),
                ] {
                    watched.t.speak(locale);
                    let page = view! { <Operations /> }.to_html();
                    assert!(page.contains(action) && page.contains("DeleteStack failed"));
                    assert_eq!(page.contains(free), simulator);
                    assert_eq!(page.contains(aws), !simulator);
                }
            });
            event["status"] = json!("ARCHIVED");
            detail(event, |_| {
                let page = view! { <Overview /> }.to_html();
                for field in ["012345678901", "left-over", "us-east-1"] {
                    assert!(page.contains(field));
                }
                assert!(
                    !view! { <Operations /> }
                        .to_html()
                        .contains("強制的にアーカイブ")
                );
            });
        }
    }

    #[test]
    fn shows_where_the_event_is() {
        detail(json!({ "startsAt": "2026-01-01T00:00:00Z" }), |watched| {
            let page = view! { <Overview /> }.to_html();
            assert!(page.contains("採点しています") && page.contains("競技中"));
            assert!(page.contains("準備済み 2 / 2 件"));
            assert!(!page.contains("CTFd"));
            let badge = scoring_badge(watched.t, watched).into_view();
            assert!(view! { {badge} }.to_html().contains("採点中"));
        });
        let over = json!({ "status": "TEARDOWN", "teardownStatus": "incomplete", "scoringAuthority": "ctfd" });
        detail(over, |_| {
            let page = view! { <Overview /> }.to_html();
            assert!(page.contains("競技は終了しました") && page.contains("CTFd"));
            assert!(
                view! { <Operations /> }
                    .to_html()
                    .contains("環境の削除が進まない場合")
            );
        });
    }
}
