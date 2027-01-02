//! One problem: what it is about, and everything that can be done with it.

use leptos::prelude::*;
use tenkacloud_ui::browser::{clock, on_resize, window};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Authors, Back, Badge, External, Loading, Notice, Pairs, Panel, Snippet, Status, Step, Title,
    Tone,
};
use tenkacloud_ui::points::Points;
use tenkacloud_ui::router::{Link, use_router};
use tenkacloud_ui::time::{local, since};
use url::Url;

use crate::answer::{Answers, OneAnswer, Study};
use crate::container::Container;
use crate::division::ReadOnly;
use crate::endpoints::{EndpointForm, Endpoints, Start};
use crate::links::{Access, CompetitionNetwork};
use crate::model::{AttackProbe, Deployment, Entry, Gate, Problem, TeamView};
use crate::panels::Panels;
use crate::played::{Played, use_played};
use crate::problems::{address, authors, badges, name};
use crate::state::{trouble, use_portal};
use crate::terminal::Terminal;
use crate::workbench::Workbench;

/// Something that keeps scoring should not be silent for longer.
const SILENCE: i64 = 2 * 60 * 1000;
/// Its end is announced from then on.
const SOON: i64 = 15 * 60 * 1000;

#[component]
pub fn ProblemPage(job: String) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let wanted = job.clone();
    // The screen is built when the problem appears, and not again when it changes.
    let is_there = Memo::new(move |_| portal.problem(&wanted).is_some());
    let back = move || {
        view! {
            <Back text=t.at("nav.problems") press=move |()| router.go("/problems") />
        }
    };
    let missing = {
        let job = job.clone();
        move || {
            let title = job.clone();
            let state = if portal.view.with(Option::is_some) {
                let body = [("jobId", job.clone())];
                view! {
                    <Notice
                        tone=Tone::Warning
                        title=t.text("problem_detail.deploy_missing_header")
                    >
                        {t.fill("problem_detail.deploy_missing_body", body)}
                    </Notice>
                }
                .into_any()
            } else {
                let waits = portal.error.with(Option::is_none);
                waits
                    .then(|| view! { <Loading text=t.at("app.loading") /> })
                    .into_any()
            };
            view! {
                <div>{back()}</div>
                <Title text=title />
                {state}
            }
        }
    };
    view! {
        {trouble(portal, t)}
        {move || {
            let problem = is_there.get().then(|| untrack(|| portal.problem(&job))).flatten();
            match problem {
                Some(problem) => {
                    let played = Played::provide(portal, problem);
                    let won = Memo::new(move |_|portal.view.with(|view| view.as_ref().is_some_and(TeamView::solo_win)));
                    view! { <Show when=move || won.get() fallback=move || view!{<Known played=played>{back()}</Known>}>
                        <Review />
                    </Show> }.into_any()
                }
                None => missing().into_any(),
            }
        }}
    }
}

/// Keep the completed run on screen. Only the host supplies review material.
#[component]
fn Review() -> impl IntoView {
    let played = use_played();
    let t = use_t();
    let title = played.part(move |problem| problem.title(t.locale()).to_owned());
    let instructions = played.part(move |problem| problem.instructions(t.locale()).cloned());
    // Everything stays where it was, and the result stands where the answer was asked for.
    view! {
        <crate::play::Leave />
        <Title text=title />
        <Badges played=played />
        <div class="task beside">
            <div class="stack read">
                {move || instructions.get().map(|text| view! { <Markdown source=text /> })}
            </div>
            <div class="stack do">
                <crate::play::Solved />
                <crate::answer::ReviewedAnswers />
            </div>
        </div>
        <Writeup />
    }
}

/// Why the problem is closed for now, or what it opens.
#[derive(Clone, Debug, PartialEq)]
enum Lock {
    NotStarted(Option<String>),
    /// Another problem comes first: its job, if it is there, and its name.
    Waits(Option<String>, String),
    /// The points for solving it first, and whether others wait for it.
    First(i64, bool),
    /// The event is over. What there is to read stays.
    Over,
    None,
}

impl Lock {
    fn of(played: Played, t: T) -> Self {
        played.portal.view.with(|view| {
            let Some(view) = view else {
                return Self::None;
            };
            if let Some(Gate::ScoringNotStarted { starts_at, .. }) = &view.event_gate {
                return Self::NotStarted(starts_at.clone());
            }
            if view.event_gate == Some(Gate::ScoringEnded) {
                return Self::Over;
            }
            let Some(progression) = &view.progression else {
                return Self::None;
            };
            let id = played.id.get_value();
            let bonus = if progression.has_bonus(&id) {
                progression.completion_bonus
            } else {
                0
            };
            let opens = progression.opens_others(&id);
            if progression.locks(&id) {
                let first = &progression.gate_problem_id;
                let gate = view.problems.iter().find(|it| it.problem_id == *first);
                let name = gate.map_or(&**first, |gate| gate.title(t.locale()));
                Self::Waits(gate.map(|gate| gate.job_id.clone()), name.to_owned())
            } else if opens || bonus > 0 {
                Self::First(bonus, opens)
            } else {
                Self::None
            }
        })
    }

    fn closes(&self) -> bool {
        matches!(self, Self::NotStarted(_) | Self::Waits(..))
    }

    fn notice(self, t: T) -> Option<AnyView> {
        let (title, body) = match self {
            Self::None => return None,
            Self::Over => {
                let body = t.text("problem_detail.over_body");
                ("problem_detail.over_header", body.into_any())
            }
            Self::NotStarted(at) => {
                let at = at.map(|at| {
                    let label = t.text("problem_detail.scoring_not_started_starts_at_label");
                    view! { <p>{label} ": " <code>{local(&at)}</code></p> }
                });
                let body = t.text("problem_detail.scoring_not_started_body");
                let body = view! {
                    <p>{body}</p>
                    {at}
                };
                ("problem_detail.scoring_not_started_header", body.into_any())
            }
            Self::Waits(job, name) => {
                let fill = |key| t.fill(key, [("gateName", name.clone())]);
                let link = job.map(|job| {
                    let text = fill("problem_detail.prerequisite_locked_gate_link");
                    view! { <p><Link to=address(&job)>{text}</Link></p> }
                });
                let body = view! {
                    <p>{fill("problem_detail.prerequisite_locked_body")}</p>
                    {link}
                };
                ("problem_detail.prerequisite_locked_header", body.into_any())
            }
            Self::First(bonus, opens) => {
                let bonus = (bonus > 0).then(|| {
                    let points = [("points", bonus.to_string())];
                    view! { <p>{t.fill("problem_detail.gate_hint_bonus", points)}</p> }
                });
                let hint =
                    opens.then(|| view! { <p>{t.text("problem_detail.gate_hint_body")}</p> });
                let title = if opens {
                    "problem_detail.gate_hint_header"
                } else {
                    "problem_detail.gate_bonus_only_header"
                };
                (title, view! { {hint} {bonus} }.into_any())
            }
        };
        Some(view! { <Notice title=t.text(title)>{body}</Notice> }.into_any())
    }
}

/// What a problem is, in a few words under its name.
#[component]
fn Badges(played: Played) -> impl IntoView {
    let t = use_t();
    let portal = played.portal;
    let entry = Memo::new(move |_| portal.entry(&played.id.read_value()));
    let badges = played.part(move |problem| entry.with(|entry| badges(problem, entry.as_ref(), t)));
    move || {
        let badge = |(tone, text)| view! { <Badge tone=tone>{text}</Badge> };
        let badges = badges.get();
        (!badges.is_empty()).then(
            || view! { <div class="row">{badges.into_iter().map(badge).collect_view()}</div> },
        )
    }
}

#[component]
fn Known(played: Played, children: Children) -> impl IntoView {
    let t = use_t();
    let portal = played.portal;
    let entry = Memo::new(move |_| portal.entry(&played.id.read_value()));
    let title =
        played.part(move |problem| entry.with(|entry| name(problem, entry.as_ref(), t.locale())));
    // The instructions begin with the same story, so it is told only where there are none, or where
    // they are still closed.
    let told = played.part(move |problem| problem.instructions(t.locale()).is_some());
    let people = played.part(move |problem| entry.with(|entry| authors(problem, entry.as_ref())));
    let lock = Memo::new(move |_| Lock::of(played, t));
    let closed = Memo::new(move |_| lock.with(Lock::closes));
    let about = move || {
        if told.get() && !closed.get() {
            return String::new();
        }
        let about = entry.with(|entry| Some(entry.as_ref()?.about(t.locale()).to_owned()));
        about.unwrap_or_default()
    };
    let local = portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    view! {
        // A run of one's own has the same way back at the same place, beside its clock.
        {(!local).then(|| view! { <div class="way-back">{children()}</div> })}
        <Title text=title about=Signal::derive(about) />
        <Badges played=played />
        {move || view! { <Authors people=people.get() /> }}
        {move || lock.get().notice(t)}
        <ReadOnly />
        <Show when=move || !closed.get()>
            <Open entry=entry over=Memo::new(move |_| lock.with(|lock| *lock == Lock::Over)) />
        </Show>
        {local.then(|| view! { <crate::play::End /> })}
    }
}

/// Everything of a problem that is not closed, in the order in which somebody needs it: the goal,
/// the way into the environment, the answer, and then what there is to look up. One's own run and
/// an event have the same page.
#[component]
fn Open(
    entry: Memo<Option<Entry>>,
    /// Nothing counts any more, so nothing asks for anything.
    over: Memo<bool>,
) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let now = clock(30_000);
    // What a problem is does not change during an event.
    let known = entry.get_untracked();
    let has_endpoints = known
        .as_ref()
        .is_some_and(|entry| !entry.endpoints.is_empty());
    let endpoints = has_endpoints.then(|| Endpoints::follow(played, t));
    let writes = !untrack(|| played.portal.read_only());
    let panels = known.filter(|entry| writes && !entry.dashboard_slots.is_empty());
    let has_panels = panels.is_some();
    let instructions = played.part(move |problem| problem.instructions(t.locale()).cloned());
    let network = played.part(|problem| problem.competition_network);
    let running = played.part(is_running);
    let lab = lab(played);
    let opens = Memo::new(move |_| {
        let waits = |endpoints: Endpoints| writes && !endpoints.waiting().is_empty();
        !over.get() && (lab.get() || endpoints.is_some_and(waits))
    });
    let status = played.part(|problem| problem.status);
    let asked = played.part(asked_for);
    let asks = Memo::new(move |_| !over.get() && running.get() && asked.get() != Asked::Nothing);
    let told = played.part(|problem| problem.cleared() && asked_for(problem) == Asked::Flag);
    let answer_title = move || {
        t.text(if told.get() {
            "play.step_result"
        } else {
            "play.step_answer"
        })
    };
    let second = Signal::derive(move || opens.get().then_some(2));
    let first = Signal::derive(move || asks.get().then_some(1));
    let problem_is_own = untrack(|| played.is_own());
    let about = played.part(move |problem| {
        enters_aws(problem).then(|| {
            t.text(if problem.in_simulator() {
                if problem_is_own {
                    "problem_panel.lab_practice"
                } else {
                    "problem_panel.lab_practice_team"
                }
            } else {
                "problem_panel.lab_account"
            })
        })
    });
    let aws = played.part(|problem| enters_aws(problem) && !problem.terminal);
    let title = Signal::derive(move || {
        t.text(if aws.get() {
            "play.step_aws"
        } else {
            "play.step_lab"
        })
    });
    let about = move || about.get().unwrap_or_default();
    // A terminal and an editor need the whole width of the page, and the score alone needs no column.
    let narrow = played.part(|problem| !problem.terminal && asked_for(problem) != Asked::Editor);
    let beside = Memo::new(move |_| narrow.get() && (opens.get() || asks.get() || over.get()));
    // What runs without trouble needs no word about it.
    let state = move || {
        let status = status.get();
        (status != Deployment::Complete).then(|| deployment(status, t))
    };
    // The style sheet lets it stand still only as far as it fits into the window.
    let side = NodeRef::<leptos::html::Div>::new();
    Effect::new(move || {
        let Some(side) = side.get() else { return };
        let measured = side.clone();
        on_resize(&side, move || {
            let height = format!("{}px", measured.offset_height());
            let style = web_sys::HtmlElement::style(&measured);
            let _ = style.set_property("--height", &height);
        });
    });
    view! {
        <Alerts now=now />
        <div class="task" class:beside=move || beside.get()>
            <div class="stack read">
                <Diagram entry=entry />
                {move || instructions.get().map(|text| view! { <Markdown source=text /> })}
            </div>
            <div class="stack do" node_ref=side>
                <Facts now=now beside_panels=has_panels />
                <Show when=move || over.get()>
                    <crate::answer::ReviewedAnswers />
                </Show>
                <Show when=move || opens.get()>
                    <Step
                        number=first
                        title=title
                        about=Signal::derive(about)
                        state=state
                    >
                        <crate::links::Launch />
                        {endpoints.map(|endpoints| view! { <Start endpoints=endpoints /> })}
                        <Container />
                        <Show when=move || running.get()>
                            <DockerTerminal />
                            <Links />
                            <Values />
                        </Show>
                    </Step>
                </Show>
                <div id="activity">
                    <Show when=move || asks.get()>
                        <Step number=second title=Signal::derive(answer_title)>
                            {move || match asked.get() {
                                Asked::Study => view! { <Study /> }.into_any(),
                                Asked::Flag => view! { <OneAnswer /> }.into_any(),
                                Asked::Flags => view! { <Answers /> }.into_any(),
                                Asked::Editor => view! { <Workbench /> }.into_any(),
                                Asked::Nothing => ().into_any(),
                            }}
                        </Step>
                    </Show>
                </div>
            </div>
        </div>
        {panels.map(|entry| view! { <Panels entry=entry endpoints=endpoints /> })}
        <Show when=move || !over.get()>
            {endpoints.map(|endpoints| view! { <EndpointForm endpoints=endpoints /> })}
        </Show>
        <Writeup />
        <Attacks />
        <Show when=move || !over.get() && network.get() && running.get()>
            <CompetitionNetwork />
        </Show>
        <Container stop=true />
    }
}

fn is_running(problem: &Problem) -> bool {
    let session = problem.container_session.as_ref();
    session.is_none_or(|session| session.status == "running")
}

/// Whether there is an environment to open, or one that is still on its way.
fn lab(played: Played) -> Memo<bool> {
    played.part(|problem| {
        let status = problem.status;
        let is_there = problem.opens_aws()
            || problem.terminal
            || problem
                .stack_outputs
                .values()
                .any(|value| is_address(value));
        problem.container_session.is_some()
            || (is_there && status == Deployment::Complete)
            || !matches!(status, Deployment::Complete | Deployment::Unknown)
    })
}

/// Whether the account in AWS is where somebody works, and not a page that runs there.
fn enters_aws(problem: &Problem) -> bool {
    problem.opens_aws() && crate::links::page(problem).is_none()
}

/// How the parts of the environment belong together.
#[component]
fn Diagram(entry: Memo<Option<Entry>>) -> impl IntoView {
    let t = use_t();
    let broken = RwSignal::new(false);
    move || {
        let source = entry.read().as_ref()?.diagram(t.locale())?.to_owned();
        let picture = if broken.get() {
            view! {
                <Notice tone=Tone::Warning>
                    {t.text("problem_detail.info_diagram_failed")} " "
                    <External to=source>{t.text("problem_detail.info_diagram_open")}</External>
                </Notice>
            }
            .into_any()
        } else {
            let text = t.text("problem_detail.info_diagram_alt");
            view! { <img src=source alt=text on:error=move |_| broken.set(true) /> }.into_any()
        };
        let label = t.text("problem_detail.info_diagram_label");
        Some(view! {
            <figure>
                <figcaption>
                    <strong>{label}</strong>
                </figcaption>
                {picture}
            </figure>
        })
    }
}

fn deployment(status: Deployment, t: T) -> AnyView {
    use Deployment::{
        ApprovalPending, AutoDeleted, Complete, Deleted, Deleting, Expired, Failed, InProgress,
        Pending, Unknown,
    };
    let (tone, moving, name) = match status {
        Pending => (Tone::Quiet, false, "PENDING"),
        ApprovalPending => (Tone::Quiet, false, "APPROVAL_PENDING"),
        InProgress => (Tone::Info, true, "IN_PROGRESS"),
        Complete => (Tone::Good, false, "COMPLETE"),
        Failed => (Tone::Bad, false, "FAILED"),
        Deleting => (Tone::Info, true, "DELETING"),
        Deleted => (Tone::Quiet, false, "DELETED"),
        Expired => (Tone::Warning, false, "EXPIRED"),
        AutoDeleted => (Tone::Quiet, false, "AUTO_DELETED"),
        Unknown => return ().into_any(),
    };
    view! {
        <Status tone=tone moving=moving>
            {t.text(&format!("quests.status_label.{name}"))}
        </Status>
    }
    .into_any()
}

/// What is wrong at the moment, or will be soon.
#[component]
fn Alerts(now: ReadSignal<i64>) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let warn = move |tone, title: &'static str, body: String| {
        view! {
            <Notice tone=tone title=t.text(title)>
                {body}
            </Notice>
        }
    };
    let failure = played.part(|problem| {
        let failed = problem.status == Deployment::Failed;
        problem.failure_reason.clone().filter(|_| failed)
    });
    let no_logs = played.part(|problem| {
        let log = problem.deploy_log.as_ref();
        log.is_some_and(|log| log.error.as_deref() == Some("unavailable"))
    });
    let no_link =
        played.part(|problem| problem.access_error.as_deref() == Some("link_unavailable"));
    let scored = played.part(|problem| {
        let scoring = problem.scoring.as_ref()?;
        let runs = scoring.keeps_scoring() && problem.status == Deployment::Complete;
        problem.last_scored_at.clone().filter(|_| runs)
    });
    let silent = move || {
        let scored = scored.get()?;
        let at = tenkacloud_core::js::parse_date(&scored)?;
        let ago = [("ago", since(Some(&scored), now.get(), t.locale()))];
        (now.get() - at > SILENCE).then(|| {
            let body = t.fill("problem_panel.stale_body", ago);
            warn(Tone::Warning, "problem_panel.stale_header", body)
        })
    };
    let ends = played.part(|problem| problem.expires_at);
    let ends_soon = move || {
        let at = ends.get().checked_mul(1000).filter(|at| *at > 0)?;
        let left = at - now.get();
        if left > SOON {
            return None;
        }
        let when = local(&tenkacloud_core::js::iso(at));
        let body = if left <= 0 {
            t.fill(
                "problem_panel.auto_delete_expired_body",
                [("expiresAt", when)],
            )
        } else {
            let minutes = left.unsigned_abs().div_ceil(60_000);
            let minutes = [("minutes", minutes.to_string())];
            let remaining = t.fill("problem_panel.auto_delete_remaining_minutes", minutes);
            let values = [("remaining", remaining), ("expiresAt", when)];
            t.fill("problem_panel.auto_delete_soon_body", values)
        };
        Some(warn(
            Tone::Warning,
            "problem_panel.auto_delete_header",
            body,
        ))
    };
    view! {
        {move || {
            failure.get().map(|why| warn(Tone::Bad, "problem_panel.failure_reason_header", why))
        }}
        {move || {
            no_logs
                .get()
                .then(|| {
                    let body = t.text("problem_panel.deployment_logs_unavailable_body");
                    warn(Tone::Warning, "problem_panel.deployment_logs_unavailable_header", body)
                })
        }}
        {move || {
            no_link
                .get()
                .then(|| {
                    let body = t.text("problem_panel.access_unavailable_body");
                    warn(Tone::Warning, "problem_panel.access_unavailable_header", body)
                })
        }}
        {silent}
        {ends_soon}
    }
}

/// What there is to learn afterwards.
#[component]
fn Writeup() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let text = played.part(move |problem| problem.writeup(t.locale()).cloned());
    let flags = played.part(|problem| {
        let flags = problem
            .scoring
            .as_ref()
            .map_or(0, |scoring| scoring.flags.len());
        if problem.cleared() { flags } else { 0 }
    });
    move || {
        let text = text.get()?;
        let count = flags.get();
        let hint = (count > 0).then(|| {
            let count = count.to_string();
            let values = [("solved", count.clone()), ("total", count)];
            view! {
                <Notice tone=Tone::Good>
                    <a href="#problem-writeup">
                        {t.fill("problem_panel.writeup_handoff", values)}
                    </a>
                </Notice>
            }
        });
        Some(view! {
            {hint}
            <div id="problem-writeup" tabindex="-1">
                <Panel title=t.text("problem_panel.writeup_heading")>
                    <Markdown source=text />
                </Panel>
            </div>
        })
    }
}

/// The points so far and whether the services of the team answer.
#[component]
fn Facts(
    now: ReadSignal<i64>,
    /// The problem draws the score in panels of its own.
    beside_panels: bool,
) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let facts = played.part(|problem| {
        let scoring = problem.scoring.as_ref();
        let worth = scoring.map(|scoring| {
            let flags = scoring.flags.iter().map(|flag| flag.points);
            scoring.points.unwrap_or_else(|| flags.sum::<Points>())
        });
        (
            problem.score,
            worth.filter(|worth| *worth > Points::default()),
            problem.application_status.clone(),
            // Points that come by the minute are late or not, which one answer never is.
            scoring
                .is_some_and(|scoring| scoring.keeps_scoring())
                .then(|| problem.last_scored_at.clone()),
            problem.cleared() && asked_for(problem) == Asked::Flag,
        )
    });
    move || {
        let (score, worth, health, scored, told) = facts.get();
        // The result of the one answer says all of it.
        if told {
            return None;
        }
        if beside_panels && worth.is_none() && health.is_none() && scored.is_none() {
            return None;
        }
        let mut items = vec![];
        if let Some(worth) = worth {
            let worth = t.points(worth).into_any();
            items.push((t.text("problem_panel.worth_label"), worth));
        }
        let score = t.points(score).into_any();
        items.push((t.text("problem_panel.current_score_label"), score));
        if let Some(health) = health {
            let tone = match &*health.overall {
                "healthy" => Tone::Good,
                "degraded" => Tone::Warning,
                "down" => Tone::Bad,
                _ => Tone::Quiet,
            };
            let counts = [
                ("healthy", health.healthy_count.to_string()),
                ("total", health.total_count.to_string()),
            ];
            let text = t.fill(&format!("problem_panel.health_{}", health.overall), counts);
            let state = view! { <Status tone=tone>{text}</Status> }.into_any();
            items.push((t.text("problem_panel.health_label"), state));
        }
        if let Some(scored) = scored {
            let scored = since(scored.as_deref(), now.get(), t.locale()).into_any();
            items.push((t.text("problem_panel.last_scored_label"), scored));
        }
        Some(view! { <div class="facts"><Pairs items=items columns=3 /></div> })
    }
}

/// TenkaCloud itself finds and opens an environment with these. Somebody who plays needs one only
/// where a text of the problem says so.
const INTERNAL: [&str; 3] = ["NamePrefix", "ParticipantViewerRoleArn", "InstanceId"];

/// Whether the text has the name as a word of its own.
fn mentions(text: &str, name: &str) -> bool {
    let mut words = text.split(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_');
    words.any(|word| word == name)
}

/// What something that the environment gave is called on the screen: in plain words, and by the name
/// that a text of the problem uses for it. `None` is for what only TenkaCloud itself needs.
pub fn called(problem: &Problem, name: &str, t: T) -> Option<String> {
    // With several clouds, each name has that of its cloud in front.
    let own = name.rsplit(": ").next().unwrap_or(name);
    let hints = problem.scoring.iter().flat_map(|scoring| &scoring.hints);
    let hints = hints.filter(|hint| hint.revealed);
    let hints = hints.filter_map(|hint| hint.content(t.locale()));
    let mut texts = problem.instructions(t.locale()).into_iter().chain(hints);
    let named = texts.any(|text| mentions(text, own));
    if INTERNAL.contains(&own) && !named {
        return None;
    }
    let key = format!("problem_output.{own}");
    Some(match t.has(&key) {
        true if named || own != name => format!("{} ({name})", t.text(&key)),
        true => t.text(&key),
        false => name.to_owned(),
    })
}

/// A value of the environment that somebody types or looks for.
#[derive(Clone, Debug, PartialEq)]
struct Given {
    called: String,
    value: String,
    /// It goes into a field or a terminal. The others are compared by eye.
    typed: bool,
}

/// What the instructions and the opened hints may send somebody to look for.
fn values(problem: &Problem, t: T) -> Vec<Given> {
    let region = problem.region.clone();
    let region = region.filter(|region| !region.is_empty() && enters_aws(problem));
    let region = region.map(|value| Given {
        called: t.text("problem_panel.region_label"),
        value,
        typed: false,
    });
    let outputs = problem.stack_outputs.iter();
    let outputs = outputs.filter(|(_, value)| !value.trim().is_empty() && !is_address(value));
    let output = |(name, value): (&String, &String)| {
        Some(Given {
            called: called(problem, name, t)?,
            value: value.clone(),
            typed: true,
        })
    };
    region
        .into_iter()
        .chain(outputs.filter_map(output))
        .collect()
}

/// The values of the environment, in the step in which somebody uses them.
#[component]
fn Values() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let shown = played.part(move |problem| values(problem, t));
    // Many texts send people to this heading. Where none does, the names say enough.
    let heading = played.part(move |problem| {
        let heading = t.text("problem_panel.stack_outputs_header");
        let text = problem.instructions(t.locale());
        text.is_some_and(|text| text.contains(&heading))
            .then_some(heading)
    });
    let item = |given: Given| {
        let value = match given.typed {
            true => view! { <Snippet text=given.value /> }.into_any(),
            false => view! { <code>{given.value}</code> }.into_any(),
        };
        view! {
            <div>
                <dt>{given.called}</dt>
                <dd>{value}</dd>
            </div>
        }
    };
    move || {
        let shown = shown.get();
        (!shown.is_empty()).then(|| {
            view! {
                <div class="values stack s">
                    {heading.get().map(|heading| view! { <h3>{heading}</h3> })}
                    <dl>{shown.into_iter().map(item).collect_view()}</dl>
                </div>
            }
        })
    }
}

/// The attacks that a problem is tried with.
#[component]
fn Attacks() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let probes = played.part(|problem| {
        let status = problem.attack_probe_status.as_ref();
        status
            .map(|status| status.probes.clone())
            .unwrap_or_default()
    });
    let summary = move || {
        probes.with(|probes| {
            let landed = probes
                .iter()
                .filter(|probe| probe.outcome == "landed")
                .count();
            let total = ("total", probes.len().to_string());
            let (tone, text) = if landed > 0 {
                let values = [("landed", landed.to_string()), total];
                let text = t.fill("problem_panel.attack_probe_summary_landed", values);
                (Tone::Warning, text)
            } else {
                let text = t.fill("problem_panel.attack_probe_summary_clear", [total]);
                (Tone::Good, text)
            };
            view! { <Status tone=tone>{text}</Status> }
        })
    };
    let probe = move |(index, probe): (usize, AttackProbe)| {
        let written = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        let name = written(probe.label).unwrap_or_else(|| {
            let index = [("index", (index + 1).to_string())];
            t.fill("problem_panel.attack_probe_default_name", index)
        });
        let landed = probe.outcome == "landed";
        let tone = match &*probe.outcome {
            "landed" => Tone::Bad,
            "blocked" => Tone::Good,
            _ => Tone::Quiet,
        };
        let delta = if landed { -probe.penalty } else { 0.into() };
        let outcome = t.fill(
            &format!("problem_panel.attack_probe_{}", probe.outcome),
            [("delta", delta.to_string())],
        );
        let symptom = written(probe.symptom);
        view! {
            <div>
                <Status tone=tone>{name} " — " {outcome}</Status>
                {symptom.map(|symptom| view! { <p class="faint small">{symptom}</p> })}
            </div>
        }
    };
    let some = Memo::new(move |_| probes.with(|probes| !probes.is_empty()));
    view! {
        <Show when=move || some.get()>
            <Panel title=t.at("problem_panel.attack_probes_header") actions=summary>
                <p class="faint small">{t.at("problem_panel.attack_probes_intro")}</p>
                {move || probes.get().into_iter().enumerate().map(probe).collect_view()}
            </Panel>
        </Show>
    }
}

/// In Codespaces a terminal reaches a service only on the computer itself, while the browser gets
/// a public name for each port.
fn in_codespaces(address: &str, page: &str) -> Option<String> {
    let address = Url::parse(address).ok()?;
    let (name, domain) = page.split_once("-5175.")?;
    let host = address.host_str()?;
    let port = host.strip_prefix(name)?.strip_prefix('-')?;
    let port = port.strip_suffix(domain)?.strip_suffix('.')?;
    let port: u16 = port.parse().ok().filter(|port| *port > 0)?;
    let plain = address.scheme() == "https"
        && address.port().is_none()
        && address.username().is_empty()
        && address.password().is_none();
    let query = address.query().map(|query| format!("?{query}"));
    let query = query.unwrap_or_default();
    plain.then(|| format!("http://localhost:{port}{}{query}", address.path()))
}

fn is_address(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.starts_with("http://") || value.starts_with("https://")
}

/// The ways to the services of the environment, but for the one with the large button.
#[component]
fn Links() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let links = played.part(move |problem| {
        let first = crate::links::page(problem).map(|(name, _)| name);
        let links = problem.stack_outputs.iter();
        let links = links.filter(|(name, value)| {
            is_address(value) && Some(*name) != first && !crate::links::is_aws_page(problem, value)
        });
        let link = |(name, value): (&String, &String)| {
            let called = called(problem, name, t)?;
            Some((called, name.clone(), value.clone()))
        };
        links.filter_map(link).collect::<Vec<_>>()
    });
    let page = window().and_then(|window| window.location().hostname().ok());
    let page = page.unwrap_or_default();
    let link = move |(called, name, address): (String, String, String)| {
        let inside = in_codespaces(&address, &page).map(|inside| {
            view! {
                <p class="faint small">
                    {t.text("problem_panel.codespaces_terminal_hint")} " " <code>{inside}</code>
                </p>
            }
        });
        let shown = view! {
            <div class="stack xxs">
                <div>
                    <Access name=name address=address />
                </div>
                {inside}
            </div>
        };
        (called, shown.into_any())
    };
    move || {
        let links = links.get();
        (!links.is_empty()).then(|| {
            let items = links.into_iter().map(&link).collect();
            view! {
                <Panel minor=true title=t.text("problem_panel.outputs_header")>
                    <Pairs items=items columns=1 />
                </Panel>
            }
        })
    }
}

/// The terminal of a container. The one of an environment in AWS is its first way in.
#[component]
fn DockerTerminal() -> impl IntoView {
    let played = use_played();
    let terminal = played.part(|problem| {
        problem.terminal && problem.status == Deployment::Complete && !problem.lab_terminal()
    });
    view! {
        <Show when=move || terminal.get()>
            <Terminal problem=played.id.get_value() />
        </Show>
    }
}

/// What a problem is answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Study,
    Flag,
    Flags,
    /// Several answers, maybe with an editor in the container.
    Editor,
    Nothing,
}

fn asked_for(problem: &Problem) -> Asked {
    let kind = problem.scoring.as_ref().map(|scoring| &*scoring.kind);
    match kind {
        _ if problem.submission.is_some() => Asked::Study,
        _ if problem.status != Deployment::Complete => Asked::Nothing,
        Some("flag") => Asked::Flag,
        Some("multi-flag") if problem.provider() == "docker" => Asked::Editor,
        Some("multi-flag") => Asked::Flags,
        _ => Asked::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tenkacloud_ui::time::now;

    use super::*;
    use crate::testing::{problem, screen};

    fn shown(added: Value, view_added: Value, test: impl FnOnce(&str, T)) {
        let entry = json!({
            "id": "p", "name": "問題", "category": "Challenge", "difficulty": 3,
            "shortDescription": "短い説明",
        });
        let mut view = json!({
            "problems": [problem("p", added), problem("gate", json!({ "name": "First" }))],
            "problemCatalog": [entry],
        });
        let added = view_added.as_object().expect("an object").clone();
        view.as_object_mut().expect("an object").extend(added);
        screen(view, |shown| {
            let html = view! { <ProblemPage job="job-p".to_owned() /> }.to_html();
            test(&html, shown.t);
        });
    }

    #[test]
    fn local_terminal_opens_in_the_first_step_and_keeps_the_console_separate() {
        for allowed in [true, false] {
            let task = problem(
                "demo",
                json!({
                    "terminal":true,"consoleKind":"simulator","awsAccountId":"demo",
                    "accessCapabilities":if allowed{vec!["console"]}else{vec![]}
                }),
            );
            screen(json!({"localPlay":true,"problems":[task]}), |shown| {
                provide_context(crate::access::Console::new(shown.portal));
                let html = view! {<ProblemPage job="job-demo".to_owned()/>}.to_html();
                let t = shown.t;
                let terminal = t.text("problem_panel.terminal_header");
                assert_eq!(html.matches(&terminal).count(), 1);
                assert!(html.find(&terminal).unwrap() < html.find("id=\"activity\"").unwrap());
                assert!(html.contains(&t.text("play.open_lab")));
                assert_eq!(html.contains(&t.text("problem_panel.open_access")), allowed);
            });
        }
    }

    #[test]
    fn old_packs_keep_all_shared_steps_in_both_languages() {
        for (prefix, section) in [
            ("AWS では、", "**AWS で動いているとき**"),
            ("On AWS, ", "**If the problem runs on AWS**"),
        ] {
            let steps = format!(
                "## One\n\n{prefix}remote.\n\nLocal step.\n\n{section}\n\nRemote steps.\n\n## Two\n\nLast step.\n\n```\nAWS では、example\n```"
            );
            for simulator in [true, false] {
                shown(
                    json!({"terminal":true,"consoleKind":if simulator{"simulator"}else{"aws"},"instructions":steps}),
                    json!({"localPlay":true}),
                    |html, _| {
                        assert!(html.contains("Local step.") && html.contains("Last step."));
                        assert!(html.contains("Remote steps.") && html.contains("remote."));
                        assert!(html.contains("AWS では、example"));
                    },
                );
            }
        }
    }

    #[test]
    fn the_values_of_the_environment_stand_in_the_step_that_opens_it() {
        let added = |text: &str| {
            json!({
                "instructions": text, "region": "test-location", "awsAccountId": "demo",
                "scoring": { "kind": "flag", "points": 100 },
                "stackOutputs": {
                    "ParameterName": "/team/hello", "NamePrefix": "internal-prefix",
                    "ParticipantViewerRoleArn": "internal-role", "InstanceId": "internal-server",
                    "ApiUrl": "", "Code": "of the author",
                },
            })
        };
        // A run of one's own and an event have the same page.
        for local in [true, false] {
            shown(
                added("Look for it."),
                json!({ "localPlay": local }),
                |html, t| {
                    let lab = html.find(&t.text("play.step_aws"));
                    let place = html.find("test-location");
                    let name = html.find("/team/hello");
                    let answer = html.find(&t.text("play.step_answer"));
                    assert!(
                        lab < place && place < name && name < answer && lab.is_some(),
                        "{html}"
                    );
                    assert!(html.contains(&t.text("problem_output.ParameterName")));
                    assert!(html.contains("of the author") && html.contains(">Code<"));
                    assert!(
                        !html.contains("internal-") && !html.contains("ApiUrl"),
                        "{html}"
                    );
                    assert!(!html.contains(&t.text("problem_panel.stack_outputs_header")));
                },
            );
        }
    }

    #[test]
    fn a_value_that_a_text_names_is_there_under_that_name() {
        let added = json!({
            "instructions": "「デプロイ出力 (詳細)」の `SsmStartSessionCommand` を貼り付けます。",
            "awsAccountId": "demo",
            "scoring": { "kind": "flag", "points": 100, "hints": [
                { "id": "a", "revealed": true, "content": "Search for `InstanceId`.", "penalty": 0 },
                { "id": "b", "revealed": false, "content": "NamePrefix", "penalty": 1 },
            ] },
            "stackOutputs": {
                "SsmStartSessionCommand": "aws ssm start-session", "InstanceId": "i-1",
                "NamePrefix": "internal-prefix",
            },
        });
        shown(added, json!({}), |html, t| {
            let heading = html.find(&format!(
                "<h3>{}</h3>",
                t.text("problem_panel.stack_outputs_header")
            ));
            assert!(
                heading.is_some() && heading < html.find("aws ssm start-session"),
                "{html}"
            );
            let plain = t.text("problem_output.SsmStartSessionCommand");
            assert!(
                html.contains(&format!("{plain} (SsmStartSessionCommand)")),
                "{html}"
            );
            assert!(html.contains("i-1") && !html.contains("internal-prefix"));
        });
    }

    #[test]
    fn says_when_points_came_last_only_where_they_come_by_the_minute() {
        for (kind, by_the_minute) in [("uptime", true), ("flag", false)] {
            shown(
                json!({ "scoring": { "kind": kind, "points": 1 } }),
                json!({}),
                |html, t| {
                    let label = t.text("problem_panel.last_scored_label");
                    assert_eq!(html.contains(&label), by_the_minute, "{html}");
                },
            );
        }
    }

    #[test]
    fn solo_instructions_are_visible_before_the_lab_and_answer() {
        let added = json!({"instructions":"Start **here**.", "awsAccountId":"demo",
                   "scoring":{"kind":"flag","points":100}});
        // An event has the same page.
        for local in [true, false] {
            shown(added.clone(), json!({"localPlay":local}), |html, t| {
                let intro = html.find("<strong>here</strong>").expect("full prompt");
                let worth = html.find("100\u{a0}点").expect("what it is worth");
                let lab = html.find(&t.text("play.step_aws")).expect("lab");
                let submit = html.find(&t.text("play.step_answer")).expect("answer");
                let numbers: Vec<_> = html.match_indices("step-number").collect();
                assert_eq!(numbers.len(), 2, "{html}");
                assert!(intro < worth && worth < lab && lab < submit);
                assert!(!html.contains("aria-expanded"));
                assert!(!html.contains("片づける"));
            });
        }
    }

    #[test]
    fn a_problem_without_an_environment_has_only_the_answer() {
        let added = json!({"scoring":{"kind":"flag","points":100}});
        shown(added, json!({"localPlay":true}), |html, t| {
            assert!(!html.contains(&t.text("play.step_lab")), "{html}");
            assert!(html.contains(&t.text("play.step_answer")));
            assert!(!html.contains("step-number"), "{html}");
        });
    }

    #[test]
    fn the_way_in_stands_in_the_first_step_and_only_once() {
        let added = json!({
            "scoring": { "kind": "flag", "points": 100 },
            "stackOutputs": {
                "Door": "http://127.0.0.1:4400/__join?ticket=a", "Help": "http://127.0.0.1:4401/",
            },
        });
        for local in [true, false] {
            shown(added.clone(), json!({"localPlay":local}), |html, t| {
                let button = format!("<span>{}", t.text("play.open_lab"));
                assert_eq!(html.matches(&button).count(), 1, "{html}");
                assert!(!html.contains(">Door<"), "{html}");
                let lab = html.find(&t.text("play.step_lab")).expect("lab");
                let way = html.find(&button).expect("the way in");
                let other = html
                    .find("http://127.0.0.1:4401/")
                    .expect("the other service");
                let answer = html.find(&t.text("play.step_answer")).expect("answer");
                assert!(lab < way && way < other && other < answer);
            });
        }
    }

    #[test]
    fn solo_service_and_points_follow_the_prompt_without_a_toggle() {
        shown(
            json!({"instructions":"Read this prompt.", "score":42, "awsAccountId":"demo",
                   "applicationStatus":{"overall":"healthy","healthyCount":1,"totalCount":1},
                   "stackOutputs":{"Sample":"output value"}}),
            json!({"localPlay":true}),
            |html, t| {
                let prompt = html.find("Read this prompt.").unwrap();
                let points = html.find("42\u{a0}点").unwrap();
                let health = html.find(&t.text("problem_panel.health_label")).unwrap();
                let lab = html.find(&t.text("play.step_aws")).unwrap();
                assert!(prompt < points && points < health && health < lab);
                assert!(html.contains("output value"));
                assert!(!html.contains("aria-expanded"));
                assert!(!html.contains("problem-writeup"));
            },
        );
    }

    #[test]
    fn solo_review_keeps_the_prompt_the_opened_hints_and_the_authorized_explanation() {
        let solved = problem(
            "p",
            json!({"name":"Sample door","instructions":"Read the prompt.","score":100,
                "writeup":"The sample opened.", "scoring":{"kind":"flag","points":100,"flagSubmitted":true,
                    "hints":[{"id":"h","revealed":true,"content":"First clue","penalty":0},
                             {"id":"paid","revealed":false,"content":"Not opened","penalty":10}]}}),
        );
        screen(
            json!({"localPlay":true,"localPlayFinished":true,"totalScore":100,"problems":[solved]}),
            |shown| {
                let t = shown.t;
                let html = view! { <ProblemPage job="job-p".to_owned() /> }.to_html();
                let parts = [
                    "Sample door",
                    "Read the prompt.",
                    &t.text("play.won"),
                    "100\u{a0}点",
                    "First clue",
                    "The sample opened.",
                ];
                let positions =
                    parts.map(|part| html.find(part).unwrap_or_else(|| panic!("missing {part}")));
                assert!(positions.is_sorted(), "{positions:?}");
                assert!(!html.contains("Not opened"));
                assert!(!html.contains("aria-expanded"));
            },
        );
    }

    #[test]
    fn a_result_accounts_for_what_it_no_longer_gave() {
        let hint = |id: &str, revealed: bool| json!({"id":id,"penalty":20,"revealed":revealed,"content":""});
        for (score, wrong, paid) in [(75, true, true), (80, false, true), (100, false, false)] {
            let scoring = json!({"kind":"flag","points":100,"flagSubmitted":true,
                                 "hints":[hint("a", paid), hint("b", false)]});
            let solved = problem("p", json!({"score":score,"scoring":scoring}));
            screen(
                json!({"localPlay":true,"localPlayFinished":true,"totalScore":score,"problems":[solved]}),
                |shown| {
                    let html = view! { <ProblemPage job="job-p".to_owned() /> }.to_html();
                    let says = |key: &str, points: &str| {
                        html.contains(&shown.t.fill(key, [("points", points.to_owned())]))
                    };
                    assert!(says("play.worth", "100"), "{html}");
                    assert_eq!(says("play.lost_wrong", "5"), wrong, "{html}");
                    assert_eq!(says("play.lost_hints", "20"), paid, "{html}");
                },
            );
        }
    }

    #[test]
    fn solo_win_stays_visible_without_motion_or_a_return_address() {
        let solved = problem(
            "p",
            json!({"score":100,"scoring":{"kind":"flag","points":100,"flagSubmitted":true}}),
        );
        screen(
            json!({"localPlay":true,"localPlayFinished":true,"totalScore":100,"problems":[solved]}),
            |shown| {
                let t = shown.t;
                let html = view! { <ProblemPage job="job-p".to_owned() /> }.to_html();
                assert!(html.contains("解けた") && html.contains("100"));
                assert!(html.contains("celebration"));
                assert!(html.contains(&t.text("nav.sign_out")));
                assert!(!html.contains(&t.text("play.end")));
            },
        );
    }

    #[test]
    fn shows_the_problem_and_its_form() {
        let added = json!({
            "scoring": { "kind": "flag", "points": 70 },
            "instructions": "Open **it**.",
            "stackOutputs": { "Url": "http://127.0.0.1:4400/", "Bucket": "b-1" },
        });
        shown(added, json!({}), |html, _| {
            // The instructions tell the whole story, so its summary does not stand above them.
            assert!(
                !html.contains("短い説明") && html.contains("<strong>it</strong>"),
                "{html}"
            );
            assert!(html.contains("href=\"http://127.0.0.1:4400/\""), "{html}");
            assert!(
                html.contains("b-1") && html.contains("70\u{a0}点"),
                "{html}"
            );
        });
        shown(json!({}), json!({}), |html, _| {
            assert!(html.contains("短い説明"), "{html}");
        });
    }

    #[test]
    fn shows_nothing_of_a_problem_that_is_closed() {
        let added = json!({ "scoring": { "kind": "flag", "points": 70 } });
        let gate = json!({ "eventGate": {
            "kind": "scoring_not_started", "startsAt": "2030-01-01T00:00:00Z",
        } });
        shown(added.clone(), gate, |html, t| {
            let title = t.text("problem_detail.scoring_not_started_header");
            assert!(html.contains(&title) && !html.contains("<form"), "{html}");
        });
        let first = json!({ "progression": {
            "gateProblemId": "gate", "gateCompleted": false, "completionBonus": 0,
            "lockedProblemIds": ["p"],
        } });
        shown(added, first, |html, _| {
            assert!(
                html.contains("/problems/job-gate") && html.contains("First"),
                "{html}"
            );
            assert!(!html.contains("<form"), "{html}");
        });
    }

    #[test]
    fn asks_for_nothing_when_the_event_is_over() {
        let added = json!({
            "scoring": { "kind": "flag", "points": 70, "hints": [
                { "id": "a", "penalty": 20, "revealed": true, "content": "Look **there**." },
                { "id": "b", "penalty": 30, "revealed": false },
            ] },
            "instructions": "Open **it**.",
            "consoleLink": true, "awsAccountId": "1", "access": ["console"],
        });
        let gate = json!({ "eventGate": { "kind": "scoring_ended", "endsAt": "x" } });
        shown(added, gate, |html, t| {
            assert!(
                html.contains(&t.text("problem_detail.over_header")),
                "{html}"
            );
            // The text, the score and the hints that were paid for stay.
            assert!(html.contains("<strong>it</strong>"), "{html}");
            assert!(html.contains("70\u{a0}点"), "{html}");
            assert!(html.contains("<strong>there</strong>"), "{html}");
            for gone in ["play.step_lab", "play.step_answer"] {
                assert!(!html.contains(&t.text(gone)), "{gone}: {html}");
            }
            assert!(!html.contains("<form"), "{html}");
        });
    }

    #[test]
    fn needs_its_container_to_run() {
        let added = |status: &str| {
            json!({
                "provider": "docker", "terminal": true, "scoring": { "kind": "flag" },
                "containerSession": { "status": status },
            })
        };
        shown(added("stopped"), json!({}), |html, _| {
            assert!(!html.contains("<form"), "{html}");
        });
        shown(added("running"), json!({}), |html, t| {
            assert!(html.contains("<form"), "{html}");
            let connect = t.text("problem_panel.terminal_connect_button");
            assert!(html.contains(&connect), "{html}");
        });
    }

    #[test]
    fn warns_of_silence_and_of_the_end() {
        let ago = |milliseconds: i64| tenkacloud_core::js::iso(now() - milliseconds);
        let added = json!({
            "scoring": { "kind": "uptime" }, "lastScoredAt": ago(SILENCE + 1000),
            "expiresAt": (now() + 5 * 60_000) / 1000,
            "attackProbeStatus": { "probes": [{ "outcome": "landed", "penalty": 5 }] },
        });
        shown(added, json!({}), |html, t| {
            assert!(
                html.contains(&t.text("problem_panel.stale_header")),
                "{html}"
            );
            assert!(
                html.contains(&t.text("problem_panel.auto_delete_header")),
                "{html}"
            );
            assert!(html.contains("-5"), "{html}");
        });
        let added = json!({ "scoring": { "kind": "uptime" }, "lastScoredAt": ago(1000) });
        shown(added, json!({}), |html, t| {
            assert!(
                !html.contains(&t.text("problem_panel.stale_header")),
                "{html}"
            );
        });
    }

    #[test]
    fn says_that_a_problem_is_not_there() {
        screen(json!({}), |shown| {
            let html = view! { <ProblemPage job="job-x".to_owned() /> }.to_html();
            let title = shown.t.text("problem_detail.deploy_missing_header");
            assert!(html.contains(&title) && html.contains("job-x"), "{html}");
        });
    }

    #[test]
    fn translates_addresses_of_codespaces() {
        let page = "my-space-5175.app.github.dev";
        let inside = |address: &str| in_codespaces(address, page);
        assert_eq!(
            inside("https://my-space-8080.app.github.dev/a?b=1").as_deref(),
            Some("http://localhost:8080/a?b=1")
        );
        assert_eq!(inside("https://other-8080.app.github.dev/"), None);
        assert_eq!(inside("http://my-space-8080.app.github.dev/"), None);
        assert_eq!(in_codespaces("https://a-80.x/", "127.0.0.1"), None);
    }
}
