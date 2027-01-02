//! Ways to the services of a problem.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::json;
use tenkacloud_core::cloud::is_console_page;
use tenkacloud_ui::browser::{Tab, window};
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::next::{Action, Step as Stage, next};
use tenkacloud_ui::parts::{Button, External, Kind, Notice, Panel, Tone};
use url::Url;

use crate::access::{Console, ConsolePage};
use crate::model::TeamView;
use crate::played::use_played;
use crate::state::about;

/// An address that can be opened: with a web protocol, and without any credentials in it.
fn openable(address: &str) -> Option<Url> {
    let address = Url::parse(address).ok()?;
    let web = ["http", "https"].contains(&address.scheme());
    let bare = address.username().is_empty() && address.password().is_none();
    (web && bare).then_some(address)
}

/// Whether the address lets somebody in only once, so that a new one is needed for each visit.
fn lets_in_once(address: &str) -> bool {
    openable(address).is_some_and(|address| {
        address.path() == "/__join" && address.query_pairs().any(|(name, _)| name == "ticket")
    })
}

#[component]
pub fn Launch() -> impl IntoView {
    let played = use_played();
    let t = use_t();
    let console = use_context::<Console>();
    let local = played
        .portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    let lab = played.part(move |p| local && p.lab_terminal());
    let target = played.part(|problem| {
        let page = problem
            .stack_outputs
            .iter()
            .find(|(_, url)| lets_in_once(url));
        let action = next(Stage::Problem {
            console: problem.allows("console") && problem.aws_account_id.is_some(),
            page: page.is_some(),
            stopped: problem
                .container_session
                .as_ref()
                .is_some_and(|s| s.status != "running"),
        });
        (action, page.map(|(name, url)| (name.clone(), url.clone())))
    });
    let action = move || match target.get() {
        (Action::OpenConsole, _) if console.is_some() => {
            let open = move |()| {
                if let Some(console) = console {
                    console.open(t, &played.job.get_value())
                }
            };
            view! {<div><Button kind=if lab.get(){Kind::Normal}else{Kind::Primary} press=open>{t.at(if local && !lab.get() {"play.open_lab"} else {"play.aws"})}</Button></div>}
                .into_any()
        }
        (Action::OpenPage, Some((name, address))) => {
            view! {<div><Access name=name address=address primary=true /></div>}.into_any()
        }
        (Action::OpenActivity, _) if !lab.get() => {
            let open = move |()| {
                let activity = tenkacloud_ui::browser::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id("activity"));
                if let Some(activity) = activity {
                    activity.scroll_into_view();
                    tenkacloud_ui::browser::focus(&activity, "input, textarea, button");
                }
            };
            view! {<div><Button kind=Kind::Primary press=open>{t.at("play.activity")}</Button></div>}.into_any()
        }
        _ => ().into_any(),
    };
    view! {
        <Show when=move ||lab.get()><crate::terminal::Terminal problem=played.id.get_value() lab=true /></Show>
        {action}
    }
}

/// The address of a service. `name` is the output it comes from.
#[component]
pub fn Access(name: String, address: String, #[prop(optional)] primary: bool) -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let local = played
        .portal
        .view
        .with_untracked(|view| view.as_ref().is_some_and(|view| view.local_play));
    let opening = RwSignal::new(false);
    let failed = RwSignal::new(false);
    let job = played.job.get_value();
    let problem = played.portal.problem(&job);
    let signs_in = problem.is_some_and(|it| it.allows("console") && !it.in_simulator());
    if signs_in
        && is_console_page(&address)
        && let Some(console) = use_context::<Console>()
    {
        return view! { <ConsolePage console=console job=job output=name /> }.into_any();
    }
    if !lets_in_once(&address) {
        return view! {
            <External to=address.clone()>
                <code>{address}</code>
            </External>
        }
        .into_any();
    }
    let name = StoredValue::new(name);
    let open = move |()| {
        let Some(tab) = Tab::open() else {
            failed.set(true);
            return;
        };
        opening.set(true);
        failed.set(false);
        spawn_local(async move {
            let portal = played.portal;
            let answer = portal.api().send::<TeamView>(Call::get("portal/me")).await;
            let view = portal.check(answer).ok();
            if opening.is_disposed() {
                return;
            }
            let fresh = view.and_then(|view| {
                let job = played.job.get_value();
                let problem = view.problems.into_iter().find(|it| it.job_id == job)?;
                problem.stack_outputs.get(&*name.read_value()).cloned()
            });
            match fresh.filter(|address| lets_in_once(address)) {
                Some(address) => tab.show(&address),
                None => failed.set(true),
            }
            opening.set(false);
        });
    };
    view! {
        <Button kind=if primary{Kind::Primary}else{Kind::Normal} busy=opening press=open>
            {t.at(if primary && local {"play.open_lab"} else if primary{"play.page"}else{"problem_panel.access_open"})}
        </Button>
        {move || {
            failed
                .get()
                .then(|| {
                    view! {
                        <Notice tone=Tone::Bad>{t.at("problem_panel.access_open_failed")}</Notice>
                    }
                })
        }}
    }
    .into_any()
}

/// A service that the problem allows to be shown to other teams.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Declared {
    id: String,
    purpose: String,
    published: bool,
}

/// A service that another team shows.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shared {
    team_id: String,
    problem_id: String,
    service_id: String,
    purpose: String,
    addresses: Vec<String>,
    port: u16,
    #[serde(default)]
    browser_available: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Network {
    declared: Vec<Declared>,
    shared: Vec<Shared>,
}

fn at_port(address: &str, port: u16) -> String {
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

/// Another site over HTTPS. This page itself must never be opened with what a team chose.
fn elsewhere(address: &str, here: Option<&str>) -> bool {
    openable(address).is_some_and(|address| {
        address.scheme() == "https" && Some(&*address.origin().ascii_serialization()) != here
    })
}

/// What the teams of a competition show each other.
#[component]
pub fn CompetitionNetwork() -> impl IntoView {
    let t = use_t();
    let played = use_played();
    let portal = played.portal;
    let network = RwSignal::new(None::<Network>);
    let failed = RwSignal::new(false);
    let changing = RwSignal::new(None::<String>);
    let path = move || about(&played.id.read_value(), "network");
    let ask = move |call: Call| async move {
        let answer = portal.check(portal.api().send::<Network>(call).await);
        let _ = failed.try_set(answer.is_err());
        if let Ok(answer) = answer {
            let _ = network.try_set(Some(answer));
        }
        let _ = changing.try_set(None);
    };
    let refresh = move |()| spawn_local(ask(Call::get(path())));
    Effect::new(move || refresh(()));
    let busy = Signal::derive(move || changing.with(Option::is_some));
    let own = move |service: Declared| {
        let id = service.id.clone();
        let changes =
            Signal::derive(move || changing.with(|changing| changing.as_ref() == Some(&id)));
        let change = move |()| {
            changing.set(Some(service.id.clone()));
            let body = json!({ "serviceId": service.id, "published": !service.published });
            spawn_local(ask(Call::post(path()).json(body)));
        };
        let action = if service.published {
            "problem_panel.network_withdraw"
        } else {
            "problem_panel.network_publish"
        };
        view! {
            <div class="row">
                <span>{service.purpose}</span>
                <Button off=busy busy=changes press=change>
                    {t.text(action)}
                </Button>
            </div>
        }
    };
    let open = move |service: Shared| {
        #[derive(Deserialize)]
        struct Handoff {
            url: String,
        }
        let Some(tab) = Tab::open() else {
            failed.set(true);
            return;
        };
        spawn_local(async move {
            let body = json!({
                "teamId": service.team_id,
                "problemId": service.problem_id,
                "serviceId": service.service_id,
            });
            let path = about(&played.id.get_value(), "public-web-handoff");
            let answer = portal.api().send(Call::post(path).json(body)).await;
            let answer: Result<Handoff, Failure> = portal.check(answer);
            let here = window().and_then(|window| window.location().origin().ok());
            let answer = answer.ok().filter(|it| elsewhere(&it.url, here.as_deref()));
            if failed.try_set(answer.is_none()).is_none()
                && let Some(Handoff { url }) = answer
            {
                tab.show(&url);
            }
        });
    };
    let other = move |service: Shared| {
        let addresses = service.addresses.iter();
        let addresses = addresses.map(|address| {
            view! { <div><code>{at_port(address, service.port)}</code></div> }
        });
        let addresses = addresses.collect_view();
        let name = format!("{}: {}", service.team_id, service.purpose);
        let button = service.browser_available.then(|| {
            let service = service.clone();
            view! {
                <Button press=move |()| open(service.clone())>
                    {t.text("problem_panel.network_open_web")}
                </Button>
            }
        });
        view! {
            <div>
                <p>{name}</p>
                {button}
                {addresses}
            </div>
        }
    };
    let nothing = move |key: &'static str| view! { <p class="faint">{t.text(key)}</p> }.into_any();
    let declared = move || {
        let declared = network.with(|network| Some(network.as_ref()?.declared.clone()))?;
        Some(if declared.is_empty() {
            nothing("problem_panel.network_no_declarations")
        } else {
            declared.into_iter().map(own).collect_view().into_any()
        })
    };
    let shared = move || {
        let shared = network.with(|network| Some(network.as_ref()?.shared.clone()))?;
        Some(if shared.is_empty() {
            nothing("problem_panel.network_no_publications")
        } else {
            shared.into_iter().map(other).collect_view().into_any()
        })
    };
    view! {
        <Panel
            minor=true
            title=t.at("problem_panel.network_header")
            actions=move || {
                view! {
                    <Button off=busy press=refresh>
                        {t.at("problem_panel.network_refresh")}
                    </Button>
                }
            }
        >
            <p>{t.at("problem_panel.network_description")}</p>
            {move || {
                failed
                    .get()
                    .then(|| {
                        view! {
                            <Notice tone=Tone::Bad>{t.at("problem_panel.network_error")}</Notice>
                        }
                    })
            }}
            {declared}
            <p class="faint">{t.at("problem_panel.network_terminal_hint")}</p>
            {shared}
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{played, problem};

    #[test]
    fn asks_for_a_new_ticket_only_where_one_is_needed() {
        assert!(lets_in_once("http://127.0.0.1:4400/__join?ticket=a"));
        assert!(!lets_in_once("http://127.0.0.1:4400/__join"));
        assert!(!lets_in_once("http://u:p@127.0.0.1/__join?ticket=a"));
        assert!(!lets_in_once("javascript:/__join?ticket=a"));
        played(problem("p", json!({})), |shown| {
            let html = |address: &str| {
                let address = address.to_owned();
                view! { <Access name="Web".to_owned() address=address /> }.to_html()
            };
            assert!(html("http://a.example/").contains("href=\"http://a.example/\""));
            let once = html("http://a.example/__join?ticket=secret");
            let open = shown.t.text("problem_panel.access_open");
            assert!(once.contains(&open) && !once.contains("secret"), "{once}");
        });
    }

    #[test]
    fn opens_only_other_sites() {
        let here = Some("https://play.example");
        assert!(elsewhere("https://team.example/x", here));
        assert!(!elsewhere("https://play.example/x", here));
        assert!(!elsewhere("http://team.example/x", here));
        assert!(!elsewhere("https://u@team.example/x", here));
        assert_eq!(at_port("fd00::1", 80), "[fd00::1]:80");
        assert_eq!(at_port("10.0.0.1", 80), "10.0.0.1:80");
    }
}
