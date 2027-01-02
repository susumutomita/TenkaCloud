//! Which screen is shown, and the frame around it.

use leptos::prelude::*;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::i18n::{T, Texts, use_t};
use tenkacloud_ui::parts::Menu;
use tenkacloud_ui::router::{Redirect, Router, use_router};
use tenkacloud_ui::shell::{LanguageMenu, Place, Section, Shell, Tool};

use crate::access::{AccessPage, Console};
use crate::config::Config;
use crate::home::Home;
use crate::login::Login;
use crate::model::{Problem, TeamView};
use crate::moments::Moments;
use crate::news::NewsPage;
use crate::problem::ProblemPage;
use crate::problems::Problems;
use crate::scores::{Scoreboard, Scores};
use crate::setup::Setup;
use crate::state::{Portal, use_portal};

pub static TEXTS: Texts = Texts {
    ja: include_str!("../locales/ja.json"),
    en: include_str!("../locales/en.json"),
    kept_as: "tenkacloud.portal.locale",
};

/// The screens behind the sign-in.
#[derive(Clone, Debug, PartialEq)]
enum Screen {
    Loading,
    Home,
    Scoreboard,
    Scores,
    News,
    Problems,
    Create,
    Problem(String),
    Access,
    Unknown,
}

fn screen(parts: &[String]) -> Screen {
    let parts: Vec<_> = parts.iter().map(String::as_str).collect();
    match *parts {
        [] => Screen::Home,
        ["scoreboard"] => Screen::Scoreboard,
        ["score-events"] => Screen::Scores,
        ["notifications"] => Screen::News,
        ["problems"] => Screen::Problems,
        ["create"] => Screen::Create,
        ["problems", job] => Screen::Problem(job.to_owned()),
        ["tools", "sso"] => Screen::Access,
        _ => Screen::Unknown,
    }
}

/// What has to be settled first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Login,
    Setup,
    Inside,
    /// Somewhere else.
    Go(&'static str),
}

fn step(portal: Portal, router: Router) -> Step {
    let path = router.path();
    let named = portal.session.with(|session| {
        let session = session.as_ref()?;
        Some(session.named)
    });
    if portal.config().keys
        && !portal.config().in_page
        && browser::fragment("invite").is_some_and(|invite| !invite.is_empty())
    {
        return Step::Login;
    }
    // A fresh tab discards the finished run in Portal::read. Clicking the
    // logo in the original tab must leave its celebration and actions intact.
    if path == "/"
        && portal.view.with(|v| {
            v.as_ref()
                .is_some_and(|v| v.local_play && v.local_play_finished && !v.solo_win())
        })
    {
        return Step::Login;
    }
    match (portal.ready.get(), named, &*path) {
        (false, ..) => Step::Wait,
        (true, None, "/login") => Step::Login,
        (true, None, _) => Step::Go("/login"),
        // An invitation leads to a further team, so its owner signs in with it first.
        (true, Some(_), "/login") if portal.invited.get() => Step::Login,
        (true, Some(_), "/login") => Step::Go("/"),
        (true, Some(_), "/setup") => Step::Setup,
        (true, Some(false), _) => Step::Go("/setup"),
        (true, Some(true), _) => Step::Inside,
    }
}

#[component]
fn App() -> impl IntoView {
    let portal = use_portal();
    let router = use_router();
    if let Some(ticket) = tenkacloud_ui::sign_in::take_fragment("local-play")
        && portal.config().local_play
        && portal.config().keys
        && !portal.config().in_page
        && portal.config().base.starts_with("http://127.0.0.1:")
    {
        return view! {<crate::play::Starting ticket=ticket local_play=true />}.into_any();
    }
    if let Some(ticket) = tenkacloud_ui::sign_in::take_fragment("play")
        && portal.config().local_play
        && portal.config().keys
    {
        return view! {<crate::play::Starting ticket=ticket />}.into_any();
    }
    let step = Memo::new(move |_| step(portal, router));
    Effect::new(move || {
        if !portal.ready.get_untracked() {
            leptos::task::spawn_local(portal.resume());
        }
    });
    (move || match step.get() {
        Step::Wait => ().into_any(),
        Step::Login => view! { <Login /> }.into_any(),
        Step::Setup => view! { <Setup /> }.into_any(),
        Step::Inside => view! { <Inside /> }.into_any(),
        Step::Go(path) => view! { <Redirect to=path /> }.into_any(),
    })
    .into_any()
}

/// The menu of the screens that a run of one's own was opened from, so that it stays the same.
fn own_places(back: &str) -> Vec<Section> {
    let origin = back.trim_end_matches("/play");
    let place = |path, name| Place {
        origin: Some(origin.to_owned()),
        ..Place::new(path, name)
    };
    let play = Place {
        here: true,
        ..place("/play", "play.nav")
    };
    let first = vec![
        play,
        place("/create", tenkacloud_ui::author::NAV),
        place("/events/new", "play.host"),
    ];
    let hosting = vec![
        place("/events", "nav.events"),
        place("/problems", "nav.problems"),
        place("/competitor-accounts", "nav.connections"),
    ];
    vec![("", first), ("", hosting)]
}

fn places(portal: Portal) -> Vec<Section> {
    if portal
        .view
        .with(|view| view.as_ref().is_some_and(|view| view.local_play))
    {
        return crate::play::local_return(portal)
            .map(|back| own_places(&back))
            .unwrap_or_default();
    }
    let news = Place {
        waiting: portal.unread(),
        ..Place::new("/notifications", "nav.notifications")
    };
    let mut quests = vec![Place::new("/problems", "nav.problems")];
    if portal.config().browser_catalog {
        quests.push(Place::new("/create", tenkacloud_ui::author::NAV));
    }
    let mut places = vec![
        (
            "nav.event_section",
            vec![
                Place::new("/", "nav.home"),
                Place::new("/scoreboard", "nav.scoreboard"),
                Place::new("/score-events", "nav.score_events"),
                news,
            ],
        ),
        ("nav.quests_section", quests),
    ];
    if portal.offers_aws() {
        places.push((
            "nav.tools_section",
            vec![Place::new("/tools/sso", "nav.sso_credentials")],
        ));
    }
    places
}

#[component]
fn RunPlace() -> impl IntoView {
    let portal = use_portal();
    let t = use_t();
    move || {
        if portal
            .view
            .with(|view| view.as_ref().is_some_and(|v| v.local_play))
            && let Some(address) = crate::play::local_return(portal)
        {
            let settings = address.trim_end_matches("/play").to_owned() + "/competitor-accounts";
            let open = Callback::new(move |()| browser::open_here(&settings));
            let items = Signal::derive(move || vec![(t.text("play.connection_settings"), open)]);
            let ready = move || portal.error.with(Option::is_none);
            let about = Signal::derive(move || {
                t.text(if ready() {
                    "play.connected"
                } else {
                    "play.disconnected"
                })
            });
            return view!{<div class="play-location" class:ready=ready><Menu icon=svg::GLOBE text=t.at("play.runs_on") about=about items=items /></div>}.into_any();
        }
        ().into_any()
    }
}

#[component]
fn Tools() -> impl IntoView {
    let portal = use_portal();
    move || {
        if portal
            .view
            .with(|view| view.as_ref().is_some_and(|view| view.local_play))
        {
            return view! {<LanguageMenu />}.into_any();
        }
        view! {<EventTools />}.into_any()
    }
}

#[component]
fn EventTools() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let score = move || {
        portal.view.with(|view| {
            view.as_ref()
                .map_or("…".into(), |view| format!("{} pt", view.total_score))
        })
    };
    let rank = move || {
        portal.board.with(|board| {
            let place = board
                .as_ref()
                .and_then(|board| Some((board.mine()?.rank, board.entries.len())));
            place.map_or("…".into(), |(rank, of)| format!("{rank}/{of}"))
        })
    };
    let follows = move || {
        t.text(if portal.follows.get() {
            "nav.auto_refresh_on"
        } else {
            "nav.auto_refresh_off"
        })
    };
    let mark = move || match portal.follows.get() {
        true => svg::STATUS_POSITIVE,
        false => svg::STATUS_STOPPED,
    };
    let team = Signal::derive(move || {
        portal
            .session
            .with(|session| session.as_ref().map(|session| session.team_name.clone()))
            .unwrap_or_default()
    });
    let items = Signal::derive(move || {
        let mut items: Vec<(String, Callback<()>)> = Vec::new();
        if !portal.read_only() {
            let rename = move |()| router.go("/setup");
            items.push((t.text("nav.change_team_name"), Callback::new(rename)));
        }
        if portal.has_teams() {
            let leave = move |()| portal.leave_team();
            items.push((t.text("nav.switch_team"), Callback::new(leave)));
        }
        let leave = move |()| portal.leave();
        items.push((t.text("nav.sign_out"), Callback::new(leave)));
        items
    });
    let member = Signal::derive(move || {
        let id = portal.member.with(|member| {
            let member = member.as_ref()?;
            Some(member.member_id.clone())
        });
        id.map(|id| t.fill("nav.member_id", [("id", id)]))
            .unwrap_or_default()
    });
    view! {
        <LanguageMenu />
        {(portal.offers_aws() && !use_router().path().starts_with("/problems/")).then(|| view! { <Consoles /> })}
        <Tool
            icon=svg::REFRESH
            text=t.at("nav.refresh_latest")
            busy=portal.refreshing
            press=move |()| portal.refresh()
        />
        <Tool
            icon=Signal::derive(mark)
            text=Signal::derive(follows)
            press=move |()| portal.follows.update(|follows| *follows = !*follows)
        />
        <Tool
            icon=svg::STATUS_POSITIVE
            text=Signal::derive(move || {
                t.fill("nav.score_and_rank", [("score", score()), ("rank", rank())])
            })
            press=move |()| router.go("/scoreboard")
        />
        <Menu icon=svg::USER_PROFILE text=team about=member items=items />
    }.into_any()
}

/// The way into the console of AWS from every screen.
#[component]
fn Consoles() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let console = use_context::<Console>();
    let open = move |job: &str| {
        if let Some(console) = console {
            console.open(t, job);
        }
    };
    let ways = Memo::new(move |_| {
        portal
            .view
            .with(|view| view.as_ref().map_or_else(Ways::default, Ways::of))
    });
    move || {
        let Ways {
            simulator,
            offers,
            jobs,
        } = ways.get();
        let label = if simulator {
            "nav.open_simulator_console"
        } else {
            "nav.open_console"
        };
        if !offers {
            return ().into_any();
        }
        if jobs.len() > 1 {
            let item =
                |(job, problem): (String, String)| (problem, Callback::new(move |()| open(&job)));
            let items: Vec<_> = jobs.into_iter().map(item).collect();
            let items = Signal::stored(items);
            return view! { <Menu icon=svg::EXTERNAL text=t.at(label) items=items /> }.into_any();
        }
        let only = jobs.into_iter().next();
        let press = move |()| match &only {
            Some((job, _)) => open(job),
            None => router.go("/tools/sso"),
        };
        view! { <Tool icon=svg::EXTERNAL text=t.at(label) press=press /> }.into_any()
    }
}

/// The problems with a console.
#[derive(Clone, Debug, PartialEq)]
struct Ways {
    /// Whether all of it is the console of the Simulator.
    simulator: bool,
    offers: bool,
    /// The job and the identifier of each problem whose account is ready.
    jobs: Vec<(String, String)>,
}

impl Default for Ways {
    /// Nothing is known yet.
    fn default() -> Self {
        Self {
            simulator: false,
            offers: true,
            jobs: vec![],
        }
    }
}

impl Ways {
    fn of(view: &TeamView) -> Self {
        let problems = &view.problems;
        let has_console = |problem: &&Problem| problem.allows("console");
        let ready = problems.iter().filter(has_console);
        let ready = ready.filter(|problem| problem.aws_account_id.is_some());
        let simulator = match ready.clone().count() {
            0 => problems.iter().any(Problem::in_simulator),
            _ => ready.clone().all(Problem::in_simulator),
        };
        let job = |problem: &Problem| (problem.job_id.clone(), problem.problem_id.clone());
        Self {
            simulator,
            offers: problems.is_empty() || problems.iter().any(|it| has_console(&it)),
            jobs: ready.map(job).collect(),
        }
    }
}

fn solo_screen(view: &TeamView) -> Screen {
    match view.problems.as_slice() {
        [problem] => Screen::Problem(problem.job_id.clone()),
        _ => Screen::Loading,
    }
}

#[component]
fn Inside() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let router = use_router();
    let console = Console::new(portal);
    provide_context(console);
    portal.follow();
    let shown = Memo::new(move |_| {
        portal.view.with(|value| match value {
            None if portal.config().local_play => Screen::Loading,
            Some(view) if view.local_play => solo_screen(view),
            _ => screen(&router.parts()),
        })
    });
    Effect::new(move |_| {
        let Some((finished, won, path)) = portal.view.with(|view| {
            let view = view.as_ref().filter(|view| view.local_play)?;
            Some((
                view.local_play_finished,
                view.solo_win(),
                view.problems
                    .first()
                    .map(|p| crate::problems::address(&p.job_id)),
            ))
        }) else {
            return;
        };
        if finished && !won {
            if let Some(address) = crate::play::results(portal) {
                browser::open_here(&address);
            } else {
                portal.leave();
            }
        } else if let Some(path) = path
            && router.path() != path
        {
            router.replace(&path);
        }
    });
    view! {
        <Shell
            title=Signal::derive(move ||t.text(if portal.view.with(|v|v.as_ref().is_some_and(|v|v.local_play)) {"app.title"} else {portal.config().title()}))
            places=Signal::derive(move || places(portal))
            location=|| view! { <RunPlace /> }
            tools=|| view! { <Tools /> }
        >
            <Moments also=move || console.trouble(t) />
            {move || match shown.get() {
                Screen::Loading => view! {<crate::play::Exit /> <p>{move || t.text(if portal.error.with(Option::is_some) {"play.retry_notice"}else{"app.loading"})}</p>}.into_any(),
                Screen::Home => view! { <Home /> }.into_any(),
                Screen::Scoreboard => view! { <Scoreboard /> }.into_any(),
                Screen::Scores => view! { <Scores /> }.into_any(),
                Screen::News => view! { <NewsPage /> }.into_any(),
                Screen::Problems => view! { <Problems /> }.into_any(),
                Screen::Problem(job) => view! { <ProblemPage job=job /> }.into_any(),
                Screen::Access if portal.offers_aws() => view! { <AccessPage /> }.into_any(),
                Screen::Create if portal.config().browser_catalog => view! { <tenkacloud_ui::author::Create /> }.into_any(),
                Screen::Create | Screen::Access | Screen::Unknown => view! { <Redirect to="/" /> }.into_any(),
            }}
        </Shell>
    }
}

/// Everything, once the server has said what it is.
#[component]
pub fn Page(config: Result<Config, String>) -> impl IntoView {
    match config {
        Ok(config) => {
            T::provide(&TEXTS);
            Router::provide();
            Portal::provide(config);
            view! { <App /> }.into_any()
        }
        Err(why) => view! { <pre class="broken">"Config load failed: " {why}</pre> }.into_any(),
    }
}

/// Reads what the server says about itself, and shows the screens.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    tenkacloud_ui::start::start(Config::read, |config| view! { <Page config=config /> });
}

#[cfg(test)]
mod tests {
    use tenkacloud_ui::i18n::check;

    use super::*;

    #[test]
    fn solo_play_never_opens_a_competition_summary() {
        use crate::testing::{problem, screen as show};
        use serde_json::json;
        for finished in [true, false] {
            let view = json!({"localPlay":true,"localPlayFinished":finished,
                "problems":[problem("p",json!({}))]});
            show(view, |shown| {
                let router = use_router();
                assert_eq!(
                    step(shown.portal, router),
                    if finished { Step::Login } else { Step::Inside }
                );
                if !finished {
                    let view = shown.portal.view.get().expect("active run");
                    assert_eq!(solo_screen(&view), Screen::Problem("job-p".into()));
                }
            });
        }
    }

    #[test]
    fn a_run_keeps_the_menu_of_the_screens_it_came_from() {
        use crate::testing::{problem, screen as show};
        use serde_json::json;
        let view = json!({"localPlay":true,"problems":[problem("p",json!({}))]});
        show(view, |shown| {
            // Nobody knows yet where it came from.
            assert!(places(shown.portal).is_empty());
            let back = "http://127.0.0.1:5174/play";
            let menu = own_places(back);
            let links: Vec<_> = menu.iter().flat_map(|(_, links)| links).collect();
            let paths: Vec<_> = links.iter().map(|link| link.path).collect();
            assert_eq!(
                paths,
                [
                    "/play",
                    "/create",
                    "/events/new",
                    "/events",
                    "/problems",
                    "/competitor-accounts"
                ]
            );
            let origin = Some("http://127.0.0.1:5174");
            assert!(links.iter().all(|link| link.origin.as_deref() == origin));
            let here: Vec<_> = links.iter().filter(|link| link.here).collect();
            assert!(matches!(&here[..], [play] if play.path == "/play"));
        });
    }

    #[test]
    fn home_link_in_the_winning_tab_keeps_the_next_actions() {
        use crate::testing::{problem, screen as show};
        use serde_json::json;
        let solved = problem(
            "p",
            json!({"score":100,"scoring":{"kind":"flag","points":100,"flagSubmitted":true}}),
        );
        show(
            json!({"localPlay":true,"localPlayFinished":true,"problems":[solved]}),
            |shown| {
                assert_eq!(step(shown.portal, use_router()), Step::Inside);
            },
        );
    }

    #[test]
    fn the_texts_are_complete() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let composed = [
            "quests.status_label.",
            "host_container.status.",
            "host_container.host_container_limit",
            "host_container.team_container_limit",
            "host_container.host_container_memory_limit",
            "host_container.container_busy",
            "next_action.not_started_",
            "next_action.ended_",
            "next_action.all_cleared_",
            "next_action.defending_",
            "division.",
            "problem_panel.attack_probe_",
            "problem_panel.health_",
            "problem_detail.endpoint_error_",
            "problem_detail.endpoint_not_",
            "scoreboard.col_",
            "sso_credentials.cli.stage_",
            "sso_credentials.cli.simulator_",
        ];
        let wrong = check::problems(TEXTS.ja, TEXTS.en, &source, &composed);
        assert_eq!(wrong, Vec::<String>::new());
    }

    #[test]
    fn finds_the_screen_of_an_address() {
        let find = |path: &str| {
            let parts: Vec<_> = path.split('/').skip(1).map(str::to_owned).collect();
            screen(&parts)
        };
        assert_eq!(screen(&[]), Screen::Home);
        assert_eq!(find("/create"), Screen::Create);
        assert_eq!(find("/score-events"), Screen::Scores);
        assert_eq!(find("/problems/a b"), Screen::Problem("a b".into()));
        assert_eq!(find("/tools/sso"), Screen::Access);
        assert_eq!(find("/course-tracks"), Screen::Unknown);
    }

    #[test]
    fn lets_nobody_in_without_a_session() {
        crate::testing::screen(serde_json::json!({}), |screen| {
            let portal = screen.portal;
            let router = use_router();
            assert_eq!(step(portal, router), Step::Inside);
            portal
                .session
                .update(|session| session.as_mut().expect("session").named = false);
            assert_eq!(step(portal, router), Step::Go("/setup"));
            portal.session.set(None);
            assert_eq!(step(portal, router), Step::Go("/login"));
            router.go("/login");
            assert_eq!(step(portal, router), Step::Login);
            portal.ready.set(false);
            assert_eq!(step(portal, router), Step::Wait);
        });
    }
}
