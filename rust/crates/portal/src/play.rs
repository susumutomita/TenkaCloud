//! Local, single-problem handoff. This side receives only the same credential as an invitation.
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Back, Button, Confirm, Kind, Loading, Notice, Panel, Tone};

use crate::model::{Gate, Problem, TeamView};
use crate::state::{Portal, about, use_portal};

const RETURN: &str = "TenkaCloud.return";
/// The organizers' screen of a page that has the whole host in it.
const ORGANIZER: &str = "https://organizer.example";
/// Where the list takes a run back. The page around the screens knows it too, in `preview.js`.
const FINISH: &str = "/play#finish=";

/// Where a try ends that the screen of the organizers in this same page started. Such a page has
/// an event for it, and shows it as a computer shows a run of one's own.
fn page_finish(portal: Portal, event: &str) -> Option<String> {
    let link = Kept::Tab.get(RETURN).filter(|_| portal.config().in_page)?;
    let (kept, address) = link.split_once(' ')?;
    let finish = address.strip_prefix(ORGANIZER)?.strip_prefix(FINISH)?;
    let plain = !finish.is_empty() && finish.bytes().all(|byte| byte.is_ascii_hexdigit());
    (kept == event && plain).then(|| address.to_owned())
}

/// Shows an event as a run of one's own, where it is one. Nothing but the screen depends on it.
pub fn as_own_run(portal: Portal, mut view: TeamView) -> TeamView {
    let event = view.team.event_id.as_deref();
    if event.is_some_and(|event| page_finish(portal, event).is_some()) {
        view.local_play = true;
        view.local_play_finished = matches!(view.event_gate, Some(Gate::ScoringEnded))
            || (!view.problems.is_empty() && view.problems.iter().all(Problem::cleared));
    }
    view
}

/// The same for whoever is signed in.
pub fn page_end(portal: Portal) -> Option<String> {
    let event = portal
        .session
        .with(|session| session.as_ref().map(|session| session.event_id.clone()))?;
    page_finish(portal, &event)
}

async fn prepare(portal: Portal, t: T, back: &str) -> Result<String, Failure> {
    let mut requested = false;
    for _ in 0..300 {
        let view: TeamView = portal.api().send(Call::get("portal/me")).await?;
        if view.local_play && view.local_play_finished {
            return Ok(back.to_owned());
        }
        let [problem] = view.problems.as_slice() else {
            return Err(Failure::Unreadable(t.text("play.unavailable")));
        };
        if let Some(session) = &problem.container_session
            && (session.status != "running" || (view.local_play && !requested))
        {
            if !requested && matches!(session.status.as_str(), "stopped" | "error" | "running") {
                let start = about(&problem.problem_id, "container/start");
                if let Err(error) = portal.api().send::<Value>(Call::post(start)).await {
                    if view.local_play && session.status == "running" {
                        return Err(Failure::Unreadable(t.text("play.resume_failed")));
                    }
                    return Err(error);
                }
                requested = true;
            } else if session.status == "error" && view.local_play {
                // The host removes a failed first start. A retained lab stays available for resume.
                return Ok(back.to_owned());
            } else if session.status == "error" {
                return Err(Failure::Unreadable(t.text("play.failed")));
            }
            browser::sleep(500).await;
            continue;
        }
        if let Some(event) = view.team.event_id {
            let destination = format!("{event} {back}");
            Kept::Tab.set(RETURN, &destination);
            if view.local_play {
                // Other tabs can resume the same run. This is a destination, never a login.
                Kept::Always.set(RETURN, &destination);
            }
        }
        return Ok(format!("/{}", path(["problems", &problem.job_id])));
    }
    Err(Failure::Unreadable(t.text("play.timeout")))
}

#[component]
pub fn Starting(ticket: String, #[prop(optional)] local_play: bool) -> impl IntoView {
    let portal = use_portal();
    let t = use_t();
    let error = RwSignal::new(None::<String>);
    let Some((port, rest)) = ticket.split_once('.') else {
        return ().into_any();
    };
    let Some((nonce, key)) = rest.split_once('.') else {
        return ().into_any();
    };
    if nonce.len() != 32 || !nonce.bytes().all(|c| c.is_ascii_hexdigit()) {
        return ().into_any();
    }
    let origin = if !local_play && port == "page" && portal.config().in_page {
        ORGANIZER.to_owned()
    } else if local_play && port.parse::<u16>().is_ok() && !portal.config().in_page {
        format!("http://127.0.0.1:{port}")
    } else {
        return ().into_any();
    };
    let back = StoredValue::new(if local_play {
        format!("{origin}/play")
    } else {
        format!("{origin}{FINISH}{nonce}")
    });
    let key = StoredValue::new(Some(key.to_owned()));
    let message = move |failure: Failure| {
        if local_play {
            t.text("play.retry_notice")
        } else {
            failure.to_string()
        }
    };
    let run = move || {
        error.set(None);
        spawn_local(async move {
            if let Some(login) = key.get_value() {
                if let Err(failure) = portal.sign_in(&login).await {
                    error.try_set(Some(message(failure)));
                    return;
                }
                key.set_value(None);
            }
            match prepare(portal, t, &back.get_value()).await {
                Ok(place) => browser::open_here(&place),
                Err(failure) => drop(error.try_set(Some(message(failure)))),
            }
        });
    };
    let leave = move |()| {
        if local_play && key.get_value().is_none() {
            spawn_local(async move {
                match portal
                    .api()
                    .send::<Value>(Call::post("portal/me/local-play/end"))
                    .await
                {
                    Ok(_) => browser::open_here(&back.get_value()),
                    Err(failure) => drop(error.try_set(Some(message(failure)))),
                }
            });
        } else {
            browser::open_here(&back.get_value());
        }
    };
    Effect::new(move |_| run());
    view! {<main class="stack"><Panel title=t.at("play.preparing")>
        {move ||match error.get(){
            None=>view!{<Loading />}.into_any(),
            Some(why)=>view!{<Notice tone=Tone::Bad>{why}</Notice>
                <Button kind=Kind::Primary press=move |()|run()>{t.at("play.retry")}</Button>
                <Button press=leave>{t.at("play.end")}</Button>}.into_any()
        }}
    </Panel></main>}
    .into_any()
}

/// The earlier handoff binds the return address to this participant session. It is navigation
/// only: neither an event ID nor a URL authorizes organizer operations.
pub fn local_return(portal: Portal) -> Option<String> {
    if page_end(portal).is_some() {
        return Some(format!("{ORGANIZER}/play"));
    }
    [Kept::Tab, Kept::Always].into_iter().find_map(|storage| {
        let link = storage.get(RETURN)?;
        checked_return(portal, &link)
    })
}

fn checked_return(portal: Portal, link: &str) -> Option<String> {
    let (event, address) = link.split_once(' ')?;
    let current = portal.session.with(|session| {
        session
            .as_ref()
            .is_some_and(|session| session.event_id == event)
    });
    let parsed = url::Url::parse(address).ok()?;
    if current
        && parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some()
        && parsed.path() == "/play"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
    {
        Some(address.to_owned())
    } else {
        None
    }
}

pub fn results(portal: Portal) -> Option<String> {
    if let Some(address) = page_end(portal) {
        return Some(address);
    }
    let address = local_return(portal)?;
    let event = portal
        .session
        .with(|s| s.as_ref().map(|session| session.event_id.clone()))?;
    Some(format!(
        "{address}?result={}",
        tenkacloud_core::js::encode_uri_component(&event)
    ))
}

#[component]
pub fn Exit() -> impl IntoView {
    let portal = use_portal();
    let t = use_t();
    let back = local_return(portal);
    let label = if back.is_some() {
        "play.all_challenges"
    } else {
        "nav.sign_out"
    };
    let is_back = back.is_some();
    let press = move |()| {
        portal.leave();
        if let Some(address) = &back {
            browser::open_here(address);
        }
    };
    if is_back {
        view! { <Back text=t.at(label) press=press /> }.into_any()
    } else {
        view! { <Button press=press>{t.at(label)}</Button> }.into_any()
    }
}

/// Ends the run before it is solved. It stands at the very end of the page, far from the way
/// back, because the environment is gone afterwards.
#[component]
pub fn End() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let asks = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(false);
    let end = move |()| {
        if let Some(address) = page_end(portal) {
            // The list tells how it ended.
            let points = portal
                .view
                .with_untracked(|view| view.as_ref().map(|view| view.total_score.to_string()));
            if let Some(points) = points {
                Kept::Tab.set(tenkacloud_ui::catalog::GIVEN_UP, &points);
            }
            portal.leave();
            browser::open_here(&address);
            return;
        }
        busy.set(true);
        error.set(false);
        spawn_local(async move {
            let call = Call::post("portal/me/local-play/end");
            let answer = portal.api().send::<Value>(call).await;
            portal.refresh();
            error.try_set(answer.is_err());
            asks.try_set(false);
            busy.try_set(false);
        });
    };
    view! {
        <section class="part stack s">
            <h2>{t.at("play.stop_title")}</h2>
            <p>{t.at("play.stop_about")}</p>
            <div>
                <Button off=busy press=move |()| asks.set(true)>
                    {t.at("play.end")}
                </Button>
            </div>
            {move || {
                error
                    .get()
                    .then(|| view! { <Notice tone=Tone::Bad>{t.at("play.action_failed")}</Notice> })
            }}
        </section>
        <Confirm
            title=t.at("play.stop_ask")
            open=asks
            action=t.at("play.end")
            busy=busy
            act=end
        >
            <p>{t.at("play.stop_warning")}</p>
        </Confirm>
    }
}

/// How a run of one's own ended. Its environment is gone by now.
#[component]
pub fn Solved() -> impl IntoView {
    let portal = use_portal();
    let t = use_t();
    let score = portal
        .view
        .with_untracked(|view| view.as_ref().map(|v| v.total_score))
        .unwrap_or_default();
    let create = local_return(portal).map(|back| {
        let create = format!("{}/create", back.trim_end_matches("/play"));
        view! {
            <Button press=move |()| browser::open_here(&create)>{t.at("create.title")}</Button>
        }
    });
    let next = match results(portal) {
        Some(next) => view! {
            <Button kind=Kind::Primary press=move |()| browser::open_here(&next)>
                {t.at("play.another")}
            </Button>
        }
        .into_any(),
        // With no list to go back to, there is still a way out.
        None => view! { <Exit /> }.into_any(),
    };
    let account = portal
        .view
        .with_untracked(|view| view.as_ref()?.problems.first()?.account());
    // The preview has no host that remembers it, and its list shows it like the one on a computer.
    if portal.config().in_page {
        let problem = portal.view.with_untracked(|view| {
            let problem = view.as_ref()?.problems.first()?;
            Some(problem.problem_id.clone())
        });
        if let Some(problem) = problem {
            let key = tenkacloud_ui::catalog::solved_in_page(&problem);
            Kept::Tab.set(&key, &score.to_string());
        }
    }
    let more = view! { <p>{t.at("play.cleaned")}</p> }.into_any();
    view! {
        <crate::answer::Won earned=t.points(score) account=account more=Some(more) fresh=true>
            {next} {create}
        </crate::answer::Won>
    }
}

/// The way back to the list from a run that is over. The list takes it in.
#[component]
pub fn Leave() -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    results(portal).map(|list| {
        let press = move |()| browser::open_here(&list);
        view! {
            <div class="own-clock">
                <div class="row apart way-back">
                    <Back text=t.at("play.all_challenges") press=press />
                </div>
            </div>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that does not know the address opens it on the network, and the screen is gone.
    #[test]
    fn the_page_around_the_screens_knows_the_way_back() {
        let page = include_str!("../../browser/web/preview.js");
        let (path, fragment) = FINISH.split_once('#').unwrap();
        assert!(page.contains(&format!(
            "url.pathname === \"{path}\" &&\n    /^#{fragment}"
        )));
        assert!(page.contains(&format!("\"{ORGANIZER}\"")));
    }
}
