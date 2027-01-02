//! Which screen is shown, and the frame around it.

use leptos::prelude::*;
use serde::Deserialize;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::{T, Texts, use_t};
use tenkacloud_ui::parts::{Button, Menu, Notice, Title, Tone};
use tenkacloud_ui::router::{Redirect, Router, use_router};
use tenkacloud_ui::shell::{LanguageMenu, Place, Section, Shell, Tool};
use tenkacloud_ui::time::now;

use crate::accounts::AccountsPage;
use crate::catalog::Offers;
use crate::config::Config;
use crate::create::NewEvent;
use crate::event::EventPage;
use crate::events::Events;
use crate::login::Login;
use crate::members::MembersPage;
use crate::problems::{ProblemPage, Problems};
use crate::report::ReportPage;
use crate::state::{Console, use_console};

pub static TEXTS: Texts = Texts {
    ja: include_str!("../locales/ja.json"),
    en: include_str!("../locales/en.json"),
    kept_as: "tenkacloud.application-admin.locale",
};

/// The screens behind the sign-in.
#[derive(Clone, Debug, PartialEq)]
enum Screen {
    Start,
    Play,
    Create,
    Events,
    NewEvent,
    Ctfd,
    Event(String),
    Report(String),
    Problems,
    Problem(String),
    Accounts,
    Members,
    Unknown,
}

fn screen(parts: &[String], config: &Config) -> Screen {
    let parts: Vec<_> = parts.iter().map(String::as_str).collect();
    match *parts {
        [] => Screen::Start,
        ["play"] if config.local_play => Screen::Play,
        ["create"] if config.local_play => Screen::Create,
        ["events"] => Screen::Events,
        ["events", "new", "ctfd"] if config.keys && !config.organizations => Screen::Ctfd,
        ["events", "new"] => Screen::NewEvent,
        ["events", event] => Screen::Event(event.to_owned()),
        ["events", event, "report"] => Screen::Report(event.to_owned()),
        ["problems"] => Screen::Problems,
        ["problems", problem] => Screen::Problem(problem.to_owned()),
        ["competitor-accounts"] if config.region.is_some() => Screen::Accounts,
        ["members"] if config.organizations => Screen::Members,
        _ => Screen::Unknown,
    }
}

/// What has to be settled first.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Login,
    Inside,
    Invitations(String, bool),
    /// Somewhere else.
    Go(String),
}

fn step(console: Console, router: Router) -> Step {
    let path = router.path();
    let signed_in = console.session.with(Option::is_some);
    match (console.ready.get(), signed_in, &*path) {
        (false, ..) => Step::Wait,
        (true, false, "/login") => Step::Login,
        (true, false, _) => {
            console.wanted.set_value(Some(path));
            Step::Go("/login".into())
        }
        (true, true, "/login") => {
            let wanted = console.wanted.get_value();
            Step::Go(wanted.unwrap_or_else(|| landing(&console.config()).into()))
        }
        (true, true, _) => match router.parts().as_slice() {
            [events, id, mode]
                if events == "events" && matches!(mode.as_str(), "project" | "print") =>
            {
                Step::Invitations(id.clone(), mode == "print")
            }
            _ => Step::Inside,
        },
    }
}

#[component]
fn App() -> impl IntoView {
    let console = use_console();
    let router = use_router();
    let step = Memo::new(move |_| step(console, router));
    Effect::new(move || {
        if !console.ready.get_untracked() {
            leptos::task::spawn_local(console.resume());
        }
    });
    // The server stops listening then.
    Effect::new(move || {
        let ends = console
            .session
            .with(|session| Some(session.as_ref()?.expires_at));
        if let Some(ends) = ends {
            browser::after(ends - now(), move || console.sign_out());
        }
    });
    move || match step.get() {
        Step::Wait => ().into_any(),
        Step::Login => view! { <Login /> }.into_any(),
        Step::Invitations(id, print) => {
            view! {<crate::invites::Invitations id=id print=print/>}.into_any()
        }
        Step::Inside => view! { <Inside /> }.into_any(),
        Step::Go(path) => view! { <Redirect to=path /> }.into_any(),
    }
}

fn landing(config: &Config) -> &'static str {
    if config.local_play {
        "/play"
    } else {
        "/events"
    }
}

fn places(config: &Config) -> Vec<Section> {
    if config.local_play {
        let mut hosting = vec![
            Place::new("/events", "nav.events"),
            Place::new("/problems", "nav.problems"),
        ];
        if config.region.is_some() {
            hosting.push(Place::new(
                "/competitor-accounts",
                "nav.competitor_accounts",
            ));
        }
        return vec![
            (
                "",
                vec![
                    Place::new("/play", "solo.nav"),
                    Place::new("/create", tenkacloud_ui::author::NAV),
                    Place::new("/events/new", "solo.host"),
                ],
            ),
            ("", hosting),
        ];
    }
    let mut run = vec![Place::new("/events", "nav.events")];
    if config.region.is_some() {
        let accounts = Place::new("/competitor-accounts", "nav.competitor_accounts");
        run.push(accounts);
    }
    let mut places = vec![
        ("nav.event_ops_section", run),
        (
            "nav.content_section",
            vec![Place::new("/problems", "nav.problems")],
        ),
    ];
    if config.organizations {
        let members = vec![Place::new("/members", "members.title")];
        places.push(("nav.admin_section", members));
    }
    places
}

#[component]
fn Unavailable() -> impl IntoView {
    let t = use_t();
    let router = use_router();
    view! {
        <Title text=t.at("local_host.unavailable_header") />
        <Notice>
            <p>{t.at("local_host.unavailable_body")}</p>
            <div>
                <Button press=move |()| router.go("/events")>
                    {t.at("local_host.go_to_events")}
                </Button>
            </div>
        </Notice>
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AvailableUpdate {
    installed: String,
    available: String,
    homebrew: bool,
}

#[component]
fn UpdateMessage(notice: AvailableUpdate) -> impl IntoView {
    let t = use_t();
    let release = format!(
        "https://github.com/susumutomita/TenkaCloud/releases/tag/{}",
        notice.available
    );
    view! {
        <Notice tone=Tone::Info>
            <p>{move || t.fill("update.available", [
                ("installed", notice.installed.clone()),
                ("available", notice.available.clone()),
            ])}</p>
            <p>{t.at("update.after_event")}</p>
            {if notice.homebrew {
                view! { <p><code>"brew update && brew upgrade tenkacloud"</code></p> }.into_any()
            } else {
                view! {
                    <p><a href=release
                        target="_blank" rel="noopener noreferrer">{t.at("update.release")}</a></p>
                }.into_any()
            }}
        </Notice>
    }
}

#[component]
fn UpdateBanner() -> impl IntoView {
    let console = use_console();
    let notice = RwSignal::new(None::<AvailableUpdate>);
    if console.config().update_check {
        Effect::new(move |_| {
            leptos::task::spawn_local(async move {
                if let Ok(Some(update)) = console
                    .send::<Option<AvailableUpdate>>(Call::get("host/update-notice"))
                    .await
                {
                    notice.try_set(Some(update));
                }
            });
        });
    }
    move || {
        notice
            .get()
            .map(|notice| view! { <UpdateMessage notice=notice /> })
    }
}

#[component]
fn Inside() -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let router = use_router();
    let config = console.config();
    let offers = Offers::provide(console);
    if config.local_play && !config.in_page {
        crate::solo::PlayConnection::provide(console);
        Effect::new(move |_| {
            browser::every(5_000, move || offers.poll());
        });
    }
    Effect::new(move || offers.load());
    // A new number builds the screen anew, which asks for everything again.
    let renewed = RwSignal::new(0);
    let refresh = move |()| {
        offers.load();
        renewed.update(|renewed| *renewed += 1);
    };
    let title = if config.organizations || (config.local_play) {
        "members.app_title"
    } else {
        "local_host.app_title"
    };
    let leave = Callback::new(move |()| console.sign_out());
    let items = Signal::derive(move || vec![(t.text("auth.sign_out"), leave)]);
    let named = Memo::new(move |_| {
        console
            .session
            .with(|session| session.as_ref()?.name.clone())
    });
    let who = move || match named.get() {
        Some(name) => view! { <Menu icon=svg::USER_PROFILE text=name items=items /> }.into_any(),
        None => view! { <Tool text=t.at("auth.sign_out") press=leave /> }.into_any(),
    };
    let sections = places(&config);
    let local_play = config.local_play && !config.in_page;
    let preview = config.in_page && crate::preview::local(console);
    let start = landing(&config);
    let shown = Memo::new(move |_| screen(&router.parts(), &config));
    view! {
        <Shell
            title=t.at(title)
            places=Signal::stored(sections)
            location=move || local_play.then(|| view! { <crate::solo::RunPlace /> })
            tools=move || {
                view! {
                    <Tool icon=svg::REFRESH text=t.at("nav.refresh_latest") press=refresh />
                    <LanguageMenu />
                    {who}
                }
            }
        >
            <UpdateBanner />
            {move || {
                renewed.track();
                match shown.get() {
                    Screen::Start => view! { <Redirect to=start /> }.into_any(),
                    Screen::Create => view! {<div class="stack"><tenkacloud_ui::author::Create /><crate::registrations::Existing preview=preview /></div>}.into_any(),
                    Screen::Play if preview => view! { <crate::preview::Play /> }.into_any(),
                    Screen::Play => view! { <crate::solo::Play /> }.into_any(),
                    Screen::Events => view! { <Events /> }.into_any(),
                    Screen::Ctfd => view! { <NewEvent ctfd_setup=true /> }.into_any(),
                    Screen::NewEvent => view! { <NewEvent /> }.into_any(),
                    Screen::Event(id) => view! { <EventPage id=id /> }.into_any(),
                    Screen::Report(id) => view! { <ReportPage id=id /> }.into_any(),
                    Screen::Problems => view! { <Problems /> }.into_any(),
                    Screen::Problem(id) => view! { <ProblemPage id=id /> }.into_any(),
                    Screen::Accounts => view! { <AccountsPage /> }.into_any(),
                    Screen::Members => view! { <MembersPage /> }.into_any(),
                    Screen::Unknown => view! { <Unavailable /> }.into_any(),
                }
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
            Console::provide(config);
            view! { <App /> }.into_any()
        }
        Err(why) => view! { <pre class="broken">"Config load failed: " {why}</pre> }.into_any(),
    }
}

/// Shows the page of the server that this module comes from.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    tenkacloud_ui::start::start(Config::read, |config| view! { <Page config=config /> });
}

#[cfg(test)]
mod tests {
    use tenkacloud_ui::i18n::check;

    use super::*;
    use crate::testing::{screen, screen_of};

    #[test]
    fn update_notice_explains_how_to_update_without_restarting() {
        screen(|_| {
            let notice = |homebrew| AvailableUpdate {
                installed: "v3.2.0".into(),
                available: "v3.3.0".into(),
                homebrew,
            };
            let brew = view! { <UpdateMessage notice=notice(true) /> }
                .into_view()
                .to_html();
            assert!(brew.contains("v3.2.0") && brew.contains("v3.3.0"));
            assert!(brew.contains("brew upgrade tenkacloud"));
            let download = view! { <UpdateMessage notice=notice(false) /> }
                .into_view()
                .to_html();
            assert!(download.contains("github.com/susumutomita/TenkaCloud/releases/tag/v3.3.0"));
            assert!(!download.contains("brew upgrade tenkacloud"));
        });
    }

    #[test]
    fn the_texts_are_complete() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let composed = [
            "competitor_accounts.bulk_outcome_",
            "competitor_accounts.setup_way_",
            "disruptions.scope_",
            "disruptions.status_",
            "disruptions.unavailable_",
            "divisions.name_",
            "divisions.rule_",
            "divisions.verdict_",
            "event_detail.schedule_error_",
            "event_detail.tab_",
            "event_list.status_label.",
            "event_list.teardown_status.",
            "event_report.skill_reason_",
            "event_report.skill_demonstrated",
            "event_report.skill_not_",
            "event_report.skill_insufficient_",
            "gate.error_reason_",
            "gate.policy_",
            "local_host.env_operation_",
            "local_host.env_status_",
            "members.invitation_",
            "members.role_",
            "members.tab_",
            "problems.status_",
            "problems.warning_",
            "next_step.",
            "first_steps.",
        ];
        let wrong = check::problems(TEXTS.ja, TEXTS.en, &source, &composed);
        assert_eq!(wrong, Vec::<String>::new());
    }

    #[test]
    fn finds_the_screen_of_an_address() {
        let find = |path: &str, config: &Config| {
            let parts: Vec<_> = path.split('/').skip(1).map(str::to_owned).collect();
            super::screen(&parts, config)
        };
        screen(|shown| {
            let config = shown.console.config();
            assert_eq!(find("/events", &config), Screen::Events);
            assert_eq!(find("/events/new", &config), Screen::NewEvent);
            assert_eq!(find("/events/e1", &config), Screen::Event("e1".into()));
            assert_eq!(
                find("/events/e1/report", &config),
                Screen::Report("e1".into())
            );
            assert_eq!(find("/problems/p1", &config), Screen::Problem("p1".into()));
            assert_eq!(find("/competitor-accounts", &config), Screen::Accounts);
            // Only a service for organizations has members.
            assert_eq!(find("/members", &config), Screen::Unknown);
        });
        let local = |config: &mut Config| (config.region, config.organizations) = (None, true);
        screen_of(local, |shown| {
            let config = shown.console.config();
            assert_eq!(find("/competitor-accounts", &config), Screen::Unknown);
            assert_eq!(find("/members", &config), Screen::Members);
            assert_eq!(find("/create", &config), Screen::Unknown);
            let names: Vec<_> = places(&config).iter().map(|(name, _)| *name).collect();
            assert_eq!(
                names,
                [
                    "nav.event_ops_section",
                    "nav.content_section",
                    "nav.admin_section"
                ]
            );
        });
    }

    #[test]
    fn solo_navigation_keeps_the_hosting_destinations() {
        for connected in [true, false] {
            screen_of(
                |config| {
                    config.local_play = true;
                    if !connected {
                        config.region = None;
                    }
                },
                |shown| {
                    let config = shown.console.config();
                    let links = places(&config);
                    let paths = links
                        .iter()
                        .flat_map(|(_, list)| list.iter().map(|item| item.path))
                        .collect::<Vec<_>>();
                    assert!(paths.starts_with(&[
                        "/play",
                        "/create",
                        "/events/new",
                        "/events",
                        "/problems"
                    ]));
                    assert_eq!(
                        paths.contains(&"/competitor-accounts"),
                        config.region.is_some()
                    );
                },
            );
        }
    }

    #[test]
    fn local_play_is_the_first_screen_without_removing_hosting() {
        screen_of(
            |config| config.local_play = true,
            |shown| {
                let config = shown.console.config();
                assert_eq!(landing(&config), "/play");
                assert_eq!(super::screen(&["play".into()], &config), Screen::Play);
                let sections = places(&config);
                assert_eq!(sections.len(), 2);
                assert_eq!(sections[1].0, "");
                assert_eq!(sections[0].0, "");
                assert_eq!(sections[0].1.len(), 3);
                assert_eq!(super::screen(&["create".into()], &config), Screen::Create);
            },
        );
    }

    #[test]
    fn nobody_gets_past_the_sign_in() {
        screen(|shown| {
            let (console, router) = (shown.console, use_router());
            assert_eq!(step(console, router), Step::Inside);
            let session = console.session.get();
            console.session.set(None);
            assert_eq!(step(console, router), Step::Go("/login".into()));
            router.replace("/login");
            assert_eq!(step(console, router), Step::Login);
            // Goes on where somebody wanted to go.
            console.session.set(session);
            assert_eq!(step(console, router), Step::Go("/events".into()));
            console.ready.set(false);
            assert_eq!(step(console, router), Step::Wait);
        });
    }
}
