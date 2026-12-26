//! What the event is now, and how far its environments are.

use leptos::prelude::*;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Badge, Button, Confirm, Notice, Pairs, Panel, Status as Mark, Subtitle, Tone,
};
use tenkacloud_ui::time::{ago, countdown, local, now};

use super::{Watched, phase_badge, use_watched};
use crate::events;
use crate::model::{Counts, Event, Job, JobStatus, Phase, Status};

/// Whether this is before, during or after the competition, and how long it has been running.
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
        phase if phase.is_over() => view! {
            <Notice title=t.at("event_detail.phase_banner_teardown_header")>
                {t.at("event_detail.phase_banner_teardown_body")}
            </Notice>
        }
        .into_any(),
        _ => view! {
            <Notice tone=Tone::Warning title=t.at("event_detail.phase_banner_setup_header")>
                {t.at("event_detail.phase_banner_setup_body")}
            </Notice>
        }
        .into_any(),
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
        let moving = jobs
            .iter()
            .any(|job| job.operation.is_some() || job.status.is_moving());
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
            <div class="stack xs">{shown}</div>
        </Panel>
    }
}

#[component]
pub fn Overview() -> impl IntoView {
    let t = use_t();
    let elsewhere = use_watched().of(|event| event.scoring_authority.as_deref() == Some("ctfd"));
    view! {
        <PhaseNotice />
        {move || {
            elsewhere
                .get()
                .then(|| view! { <Notice>{t.at("local_host.ctfd_scoring_detail")}</Notice> })
        }}
        <Summary />
        <Way />
        <Progress />
    }
}

/// For when something went wrong.
#[component]
pub fn Operations() -> impl IntoView {
    let t = use_t();
    let watched = use_watched();
    let status = watched.of(|event| event.status);
    let local = !watched.console.config().organizations;
    let asking = RwSignal::new(false);
    let put_away = move |()| {
        asking.set(false);
        leptos::task::spawn_local(async move {
            watched.busy.set(Some("archive"));
            watched.failed.set(None);
            match events::archive(watched.console, &watched.id()).await {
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
        (status.get() == Status::Teardown).then(|| {
            view! {
                <Notice tone=Tone::Warning title=t.at("event_detail.rescue_header")>
                    <p>{t.at("event_detail.rescue_body")}</p>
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
                title=t.at("event_detail.modal_force_archive_alert_header")
            >
                {t.at("event_detail.modal_force_archive_alert_body")}
            </Notice>
        </Confirm>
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
    fn shows_where_the_event_is() {
        detail(json!({ "startsAt": "2026-01-01T00:00:00Z" }), |watched| {
            let page = view! { <Overview /> }.to_html();
            assert!(page.contains("競技中 (Live)") && page.contains("RUNNING"));
            assert!(page.contains("準備済み 2 / 2 件"));
            assert!(!page.contains("CTFd"));
            let badge = scoring_badge(watched.t, watched).into_view();
            assert!(view! { {badge} }.to_html().contains("採点中"));
        });
        let over = json!({ "status": "TEARDOWN", "teardownStatus": "incomplete", "scoringAuthority": "ctfd" });
        detail(over, |_| {
            let page = view! { <Overview /> }.to_html();
            assert!(page.contains("終了 / teardown") && page.contains("CTFd"));
            assert!(
                view! { <Operations /> }
                    .to_html()
                    .contains("operator rescue")
            );
        });
    }
}
