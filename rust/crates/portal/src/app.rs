//! Which screen is shown, and the frame around it.

use leptos::prelude::*;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::i18n::{T, Texts, use_t};
use tenkacloud_ui::parts::{Confirm, Menu};
use tenkacloud_ui::router::{Redirect, Router, use_router};
use tenkacloud_ui::shell::{LanguageMenu, Place, Section, Shell, Tool};

use crate::access::{AccessPage, Console};
use crate::config::Config;
use crate::home::Home;
use crate::login::Login;
use crate::model::TeamView;
use crate::moments::Moments;
use crate::news::NewsPage;
use crate::problem::ProblemPage;
use crate::problems::Problems;
use crate::scores::{Scoreboard, Scores};
use crate::services::Services;
use crate::setup::{Rename, Setup};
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
    /// The ways into the clouds: of one problem, or of all.
    Access(Option<String>),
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
        ["tools", "sso"] => Screen::Access(None),
        ["tools", "sso", job] => Screen::Access(Some(job.to_owned())),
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
        (true, Some(false), "/setup") => Step::Setup,
        // Whoever has a name changes it where they are.
        (true, Some(true), "/setup") => Step::Go("/"),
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
fn own_places(back: &str, plays: bool) -> Vec<Section> {
    let origin = back.trim_end_matches("/play");
    let place = |path, name| Place {
        origin: Some(origin.to_owned()),
        ..Place::new(path, name)
    };
    let play = Place {
        here: plays,
        ..place("/play", "play.nav")
    };
    let first = vec![
        play,
        place("/create", tenkacloud_ui::author::NAV),
        place("/events/new", "play.host"),
    ];
    let hosting = vec![
        place("/events", "nav.events"),
        place("/problems", "nav.catalog"),
        place("/competitor-accounts", "nav.connections"),
    ];
    vec![("", first), ("", hosting)]
}

/// Whether a run still has a cloud to go into. What was prepared there is gone once it is over.
fn is_offered(portal: Portal) -> bool {
    let over = portal.view.with(|view| {
        let view = view.as_ref();
        view.is_some_and(|view| view.local_play_finished)
    });
    portal.offers_aws() && !over
}

fn places(portal: Portal) -> Vec<Section> {
    if portal
        .view
        .with(|view| view.as_ref().is_some_and(|view| view.local_play))
    {
        let plays = !crate::access::is_here(&use_router().path());
        let back = crate::play::local_return(portal);
        let mut places = back
            .map(|back| own_places(&back, plays))
            .unwrap_or_default();
        if is_offered(portal) && !places.is_empty() {
            places.push(("", vec![Place::new("/tools/sso", "nav.sso_credentials")]));
        }
        return places;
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

/// What the menu of the team asks in front of the page.
#[derive(Clone, Copy)]
struct Asks {
    rename: RwSignal<bool>,
    leave: RwSignal<bool>,
}

/// Signing in again takes the key of the team, which this browser does not keep.
#[component]
fn Questions(asks: Asks) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let about = if portal.config().keys {
        "nav.sign_out_key"
    } else {
        "nav.sign_out_account"
    };
    view! {
        <Rename open=asks.rename />
        <Confirm
            title=t.at("nav.sign_out_ask")
            open=asks.leave
            action=t.at("nav.sign_out")
            act=move |()| portal.leave()
        >
            <p>{t.at(about)}</p>
        </Confirm>
    }
}

#[component]
fn EventTools() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let asks = expect_context::<Asks>();
    let router = use_router();
    let score = move || {
        portal.view.with(|view| {
            view.as_ref()
                .map_or("…".into(), |view| t.points(view.total_score))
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
        true => svg::STATUS_IN_PROGRESS,
        false => svg::STATUS_STOPPED,
    };
    // Whoever asks for the newest state sees when it is there.
    let fetched = RwSignal::new(false);
    // What happens by itself leaves the button alone.
    let asked = RwSignal::new(false);
    let fetch = move |()| {
        portal.refresh();
        asked.set(true);
        leptos::task::spawn_local(async move {
            while portal.refreshing.try_get_untracked() == Some(true) {
                browser::sleep(100).await;
            }
            asked.try_set(false);
            fetched.try_set(true);
            browser::sleep(2000).await;
            fetched.try_set(false);
        });
    };
    let fetches = move || match fetched.get() {
        true => svg::STATUS_POSITIVE,
        false => svg::REFRESH,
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
            let rename = move |()| asks.rename.set(true);
            items.push((t.text("nav.change_team_name"), Callback::new(rename)));
        }
        if portal.has_teams() {
            let leave = move |()| portal.leave_team();
            items.push((t.text("nav.switch_team"), Callback::new(leave)));
        }
        let leave = move |()| asks.leave.set(true);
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
        <Tool
            icon=Signal::derive(fetches)
            text=t.at("nav.refresh_latest")
            busy=asked
            press=fetch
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
            leads=true
            press=move |()| router.go("/scoreboard")
        />
        <Menu icon=svg::USER_PROFILE text=team about=member items=items />
    }
    .into_any()
}

/// A run has its problem and the ways into the cloud of that problem.
fn solo_screen(view: &TeamView, path: &str) -> Screen {
    match view.problems.as_slice() {
        [problem]
            if crate::access::is_here(path) && problem.in_cloud() && !view.local_play_finished =>
        {
            Screen::Access(Some(problem.job_id.clone()))
        }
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
    let asks = Asks {
        rename: RwSignal::new(false),
        leave: RwSignal::new(false),
    };
    provide_context(asks);
    portal.follow();
    let services = Services::watch(portal, t);
    let shown = Memo::new(move |_| {
        portal.view.with(|value| match value {
            None if portal.config().local_play => Screen::Loading,
            Some(view) if view.local_play => solo_screen(view, &router.path()),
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
            && (finished || !crate::access::is_here(&router.path()))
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
            <Moments also=move || view! { {services.notices(t)} {console.trouble(t)} } />
            <Questions asks=asks />
            {move || match shown.get() {
                Screen::Loading => view! {<crate::play::Exit /> <p>{move || t.text(if portal.error.with(Option::is_some) {"play.retry_notice"}else{"app.loading"})}</p>}.into_any(),
                Screen::Home => view! { <Home /> }.into_any(),
                Screen::Scoreboard => view! { <Scoreboard /> }.into_any(),
                Screen::Scores => view! { <Scores /> }.into_any(),
                Screen::News => view! { <NewsPage /> }.into_any(),
                Screen::Problems => view! { <Problems /> }.into_any(),
                Screen::Problem(job) => view! { <ProblemPage job=job /> }.into_any(),
                Screen::Access(job) if portal.offers_aws() => view! { <AccessPage job=job /> }.into_any(),
                Screen::Create if portal.config().browser_catalog => view! { <tenkacloud_ui::author::Create /> }.into_any(),
                Screen::Create | Screen::Access(_) | Screen::Unknown => view! { <Redirect to="/" /> }.into_any(),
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
                    assert_eq!(solo_screen(&view, "/"), Screen::Problem("job-p".into()));
                    // Its problem is in AWS, so the ways in have a screen here too.
                    let access = Screen::Access(Some("job-p".into()));
                    assert_eq!(solo_screen(&view, "/tools/sso"), access);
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
            let menu = own_places(back, true);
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
    fn the_ways_into_the_cloud_end_with_the_run() {
        use crate::testing::{problem, screen as show};
        use serde_json::json;
        for (finished, offered) in [(false, true), (true, false)] {
            let view = json!({"localPlay":true,"localPlayFinished":finished,
                "problems":[problem("p",json!({}))]});
            show(view, |shown| {
                assert_eq!(is_offered(shown.portal), offered);
            });
        }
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
            "problem_output.",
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
        assert_eq!(find("/tools/sso"), Screen::Access(None));
        assert_eq!(find("/tools/sso/job"), Screen::Access(Some("job".into())));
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
