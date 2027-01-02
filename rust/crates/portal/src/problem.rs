//! One problem: what it is about, and everything that can be done with it.

use leptos::prelude::*;
use tenkacloud_ui::browser::{clock, window};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::markdown::Markdown;
use tenkacloud_ui::parts::{
    Authors, Badge, Button, External, Loading, Notice, Pairs, Panel, Status, Title, Tone,
};
use tenkacloud_ui::router::{Link, use_router};
use tenkacloud_ui::time::{local, since};
use url::Url;

use crate::access::provider_name;
use crate::answer::{Answers, OneAnswer, Study};
use crate::container::Container;
use crate::division::ReadOnly;
use crate::endpoints::{EndpointForm, Endpoints, Start};
use crate::links::{Access, CompetitionNetwork};
use crate::model::{AttackProbe, Deployment, Entry, Gate, Problem, TeamView};
use crate::panels::Panels;
use crate::played::{Played, use_played};
use crate::problems::{address, authors, kind, name};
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
            <Button press=move |()| router.go("/problems")>
                {t.at("problem_detail.back_button")}
            </Button>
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
                <Title text=title>{back()}</Title>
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
    view! {
        <Title text=title />
        <crate::play::Solved />
        <Writeup />
        <crate::answer::ReviewedAnswers />
        {move ||instructions.get().map(|text|view!{<Markdown source=text />})}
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

#[component]
fn Known(played: Played, children: Children) -> impl IntoView {
    let t = use_t();
    let portal = played.portal;
    let entry = Memo::new(move |_| portal.entry(&played.id.read_value()));
    let title =
        played.part(move |problem| entry.with(|entry| name(problem, entry.as_ref(), t.locale())));
    let about = move || {
        let about = entry.with(|entry| Some(entry.as_ref()?.about(t.locale()).to_owned()));
        about.unwrap_or_default()
    };
    let people = played.part(move |problem| entry.with(|entry| authors(problem, entry.as_ref())));
    let lock = Memo::new(move |_| Lock::of(played, t));
    let closed = Memo::new(move |_| lock.with(Lock::closes));
    let local = portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    view! {
        <Title text=title about=Signal::derive(about)>
            {(!local).then(|| view!{<crate::play::Finish /> {children()} })}
        </Title>
        {move || view! { <Authors people=people.get() /> }}
        {move || lock.get().notice(t)}
        <ReadOnly />
        <Show when=move || !closed.get()>
            <Open entry=entry />
        </Show>
    }
}

/// Everything of a problem that is not closed.
#[component]
fn Open(entry: Memo<Option<Entry>>) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    // What a problem is does not change during an event.
    let known = entry.get_untracked();
    let has_endpoints = known
        .as_ref()
        .is_some_and(|entry| !entry.endpoints.is_empty());
    let endpoints = has_endpoints.then(|| Endpoints::follow(played, t));
    let writes = !untrack(|| played.portal.read_only());
    let panels = known
        .clone()
        .filter(|entry| writes && !entry.dashboard_slots.is_empty());
    let local = played
        .portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    if local {
        let instructions = played.part(move |problem| problem.instructions(t.locale()).cloned());
        return view! {
            {move ||instructions.get().map(|text|view!{<Markdown source=text />})}
            <Panel minor=true title=t.at("play.details")>
                <Facts now=clock(30_000) local=true />
                <Attacks />
            </Panel>
            <Panel title=t.at("play.step_lab")>
                <crate::links::Launch />
                {endpoints.map(|endpoints|view!{<Start endpoints=endpoints />})}
            </Panel>
            <div id="activity" class="stack"><Play /></div>
            {endpoints.map(|endpoints|view!{<EndpointForm endpoints=endpoints />})}
            {panels.map(|entry|view!{<Panels entry=entry endpoints=endpoints />})}
        }
        .into_any();
    }
    view! {
        <crate::links::Launch />
        {endpoints.map(|endpoints| view! { <Start endpoints=endpoints /> })}
        {known.is_some().then(|| view! { <Info entry=entry /> })}
        <div id="activity" class="stack"><Play /></div>
        {endpoints.map(|endpoints| view! { <EndpointForm endpoints=endpoints /> })}
        {panels.map(|entry| view! { <Panels entry=entry endpoints=endpoints /> })}
    }
    .into_any()
}

#[component]
fn Info(entry: Memo<Option<Entry>>) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let facts = move || {
        let entry = entry.get()?;
        let provider = provider_name(entry.provider()).to_owned();
        let tone = if provider == "AWS" {
            Tone::Quiet
        } else {
            Tone::Good
        };
        let kind = played.part({
            let entry = entry.clone();
            move |problem| problem.is_battle(Some(&entry))
        });
        kind.track();
        let kind = kind_of(played, &entry, t);
        let items = vec![
            (t.text("problem_detail.info_category"), kind),
            (
                t.text("problem_detail.info_difficulty"),
                t.difficulty(entry.difficulty).into_any(),
            ),
            (
                t.text("problem_detail.info_runtime"),
                view! { <Badge tone=tone>{provider}</Badge> }.into_any(),
            ),
        ];
        Some(view! {
            <Pairs items=items columns=2 apart=true />
            <div>
                <strong>{t.text("problem_detail.info_description_label")}</strong>
                <p class="said">{entry.about(t.locale()).to_owned()}</p>
            </div>
        })
    };
    let broken = RwSignal::new(false);
    let diagram = move || {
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
    };
    let instructions = played.part(move |problem| problem.instructions(t.locale()).cloned());
    let instructions = move || {
        instructions.get().map(|text| {
            view! {
                <div>
                    <strong>{t.text("problem_detail.info_instructions_label")}</strong>
                    <Markdown source=text />
                </div>
            }
        })
    };
    view! {
        <Panel title=t.at("problem_detail.info_header")>
            <div class="stack m">{facts} {diagram} {instructions}</div>
        </Panel>
    }
}

fn kind_of(played: Played, entry: &Entry, t: T) -> AnyView {
    let problem = played.portal.problem(&played.job.read_value());
    problem
        .map(|problem| kind(&problem, Some(entry), t))
        .into_any()
}

fn scoring_kind(problem: &Problem) -> Option<&'static str> {
    Some(match &*problem.scoring.as_ref()?.kind {
        "flag" => "problem_panel.kind_flag",
        "multi-flag" => "problem_panel.kind_multi_flag",
        "uptime" | "uptime-flat" | "uptime-multi" => "problem_panel.kind_uptime",
        "phased-polling" => "problem_panel.kind_phased",
        "attack-detection" => "problem_panel.kind_attack",
        _ => "problem_panel.kind_unknown",
    })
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
                <Panel minor=true title=t.text("problem_panel.writeup_heading")>
                    <Markdown source=text />
                </Panel>
            </div>
        })
    }
}

#[component]
fn Facts(now: ReadSignal<i64>, #[prop(optional)] local: bool) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let facts = played.part(|problem| {
        (
            problem.region.clone().filter(|region| !region.is_empty()),
            problem.score,
            problem.application_status.clone(),
            problem.last_scored_at.clone(),
        )
    });
    move || {
        let (region, score, health, scored) = facts.get();
        let mut items = vec![];
        let score = format!("{score} pt").into_any();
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
        if let Some(region) = region {
            let region = view! { <code>{region}</code> }.into_any();
            let label = if local {
                "play.lab_location"
            } else {
                "problem_panel.region_label"
            };
            items.push((t.text(label), region));
        }
        let scored = since(scored.as_deref(), now.get(), t.locale()).into_any();
        items.push((t.text("problem_panel.last_scored_label"), scored));
        view! { <Pairs items=items columns=1 /> }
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
            <Panel minor=true title=t.at("problem_panel.attack_probes_header") actions=summary>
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

/// What the environment gave: ways to its services first, and the rest for those who want it.
#[component]
fn Outputs() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let local = played
        .portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|v| v.local_play));
    let outputs = played.part(|problem| problem.stack_outputs.clone());
    let page = window().and_then(|window| window.location().hostname().ok());
    let page = page.unwrap_or_default();
    let link = move |(name, address): (String, String)| {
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
                    <Access name=name.clone() address=address />
                </div>
                {inside}
            </div>
        };
        (name, shown.into_any())
    };
    let part = move |addresses: bool| {
        let outputs = outputs.get().into_iter();
        let outputs = outputs.filter(|(_, value)| is_address(value) == addresses);
        outputs.collect::<Vec<_>>()
    };
    let links = move || {
        let links = part(true);
        (!links.is_empty()).then(|| {
            let items = links.into_iter().map(&link).collect();
            view! {
                <Panel minor=true title=t.text("problem_panel.outputs_header")>
                    <Pairs items=items columns=1 />
                </Panel>
            }
        })
    };
    let rest = move || {
        let rest = part(false);
        (!rest.is_empty()).then(|| {
            let item =
                |(name, value): (String, String)| (name, view! { <code>{value}</code> }.into_any());
            let items = rest.into_iter().map(item).collect();
            view! {
                <Panel minor=true title=t.text(if local {"play.lab_details"}else{"problem_panel.stack_outputs_detail_header"})>
                    <Pairs items=items columns=1 />
                </Panel>
            }
        })
    };
    view! {
        {links}
        {rest}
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

fn asked(problem: &Problem) -> Asked {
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

/// Everything that needs the environment to run.
#[component]
fn Running(#[prop(optional)] local: bool) -> impl IntoView {
    let played = use_played();
    let network = played.part(|problem| problem.competition_network);
    let terminal = played.part(move |problem| {
        problem.terminal
            && problem.status == Deployment::Complete
            && !(local && problem.lab_terminal())
    });
    let asked = played.part(asked);
    view! {
        <Show when=move || network.get()>
            <CompetitionNetwork />
        </Show>
        <Show when=move || terminal.get()>
            <Terminal problem=played.id.get_value() />
        </Show>
        {(!local).then(||view!{<Outputs />})}
        {move || match asked.get() {
            Asked::Study => view! { <Study /> }.into_any(),
            Asked::Flag => view! { <OneAnswer /> }.into_any(),
            Asked::Flags => view! { <Answers /> }.into_any(),
            Asked::Editor => view! { <Workbench /> }.into_any(),
            Asked::Nothing => ().into_any(),
        }}
    }
}

#[component]
fn Play() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let now = clock(30_000);
    let title = played.part(move |problem| problem.title(t.locale()).to_owned());
    let score = played.part(|problem| (scoring_kind(problem), problem.score));
    let about = move || match score.get() {
        (Some(kind), score) => format!("{} / {score} pt", t.text(kind)),
        (None, score) => format!("{score} pt"),
    };
    let status = played.part(|problem| problem.status);
    let local = played
        .portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    let running = played.part(|problem| {
        let session = problem.container_session.as_ref();
        session.is_none_or(|session| session.status == "running")
    });
    if local {
        let title = played.part(move |problem| {
            t.text(if problem.can_be_finished() {
                "play.step_answer"
            } else {
                "play.step_activity"
            })
        });
        return view! {
            <Panel title=title>
                <div class="stack m">
                    <Alerts now=now />
                    <Container />
                    <Show when=move || running.get()><Running local=true /><Outputs /></Show>
                    <Writeup />
                </div>
            </Panel>
        }
        .into_any();
    }
    view! {
        <Panel
            title=title
            about=Signal::derive(about)
            actions=move || deployment(status.get(), t)
        >
            <div class="stack m">
                <Facts now=now />
                <Alerts now=now />
                <Writeup />
                <Container />
                <Attacks />
                <Show when=move || running.get()>
                    <Running />
                </Show>
            </div>
        </Panel>
    }
    .into_any()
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
                assert_eq!(html.contains(&t.text("play.aws")), allowed);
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
    fn only_local_play_labels_the_location_in_plain_language() {
        for local in [true, false] {
            shown(
                json!({"region": "test-location"}),
                json!({"localPlay": local}),
                |html, t| {
                    assert!(html.contains("test-location"));
                    assert_eq!(html.contains(&t.text("play.lab_location")), local);
                    assert_eq!(html.contains(&t.text("problem_panel.region_label")), !local);
                },
            );
        }
    }

    #[test]
    fn solo_instructions_are_visible_before_the_lab_and_answer() {
        let added =
            json!({"instructions":"Start **here**.", "scoring":{"kind":"flag","points":100}});
        shown(added, json!({"localPlay":true}), |html, t| {
            let intro = html.find("<strong>here</strong>").expect("full prompt");
            let lab = html.find(&t.text("play.step_lab")).expect("lab");
            let submit = html.find(&t.text("play.step_answer")).expect("answer");
            assert!(intro < lab && lab < submit);
            assert!(!html[..intro].contains("詳しい手順を読む"));
        });
    }

    #[test]
    fn solo_service_and_points_follow_the_prompt_without_a_toggle() {
        shown(
            json!({"instructions":"Read this prompt.", "score":42,
                   "applicationStatus":{"overall":"healthy","healthyCount":1,"totalCount":1},
                   "stackOutputs":{"Sample":"output value"}}),
            json!({"localPlay":true}),
            |html, t| {
                let prompt = html.find("Read this prompt.").unwrap();
                let points = html.find("42 pt").unwrap();
                let health = html.find(&t.text("problem_panel.health_label")).unwrap();
                let lab = html.find(&t.text("play.step_lab")).unwrap();
                assert!(prompt < points && points < health && health < lab);
                assert!(html.contains("output value"));
                assert!(!html.contains("aria-expanded"));
                assert!(!html.contains("problem-writeup"));
            },
        );
    }

    #[test]
    fn solo_review_keeps_the_authorized_explanation_and_opened_hints_before_the_prompt() {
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
                    &t.text("play.won"),
                    "100 点",
                    "The sample opened.",
                    "First clue",
                    "Read the prompt.",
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
        shown(added, json!({}), |html, t| {
            assert!(
                html.contains("短い説明") && html.contains("<strong>it</strong>"),
                "{html}"
            );
            assert!(html.contains("href=\"http://127.0.0.1:4400/\""), "{html}");
            assert!(html.contains("b-1") && html.contains("+70 pt"), "{html}");
            assert!(html.contains(&t.text("problem_panel.kind_flag")), "{html}");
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
