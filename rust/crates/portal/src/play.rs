//! Local, single-problem handoff. This side receives only the same credential as an invitation.
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use tenkacloud_ui::browser::{self, Kept};
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Kind, Loading, Notice, Panel, Tone};

use crate::model::TeamView;
use crate::state::{Portal, about, use_portal};

const RETURN: &str = "TenkaCloud.return";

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
            Kept::Tab.set(RETURN, &format!("{event} {back}"));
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
        "https://organizer.example".to_owned()
    } else if local_play && port.parse::<u16>().is_ok() && !portal.config().in_page {
        format!("http://127.0.0.1:{port}")
    } else {
        return ().into_any();
    };
    let back = StoredValue::new(if local_play {
        format!("{origin}/play")
    } else {
        format!("{origin}/events#finish={nonce}")
    });
    let key = StoredValue::new(Some(key.to_owned()));
    let run = move || {
        error.set(None);
        spawn_local(async move {
            if let Some(login) = key.get_value() {
                if let Err(failure) = portal.sign_in(&login).await {
                    error.try_set(Some(failure.to_string()));
                    return;
                }
                key.set_value(None);
            }
            match prepare(portal, t, &back.get_value()).await {
                Ok(place) => browser::open_here(&place),
                Err(failure) => drop(error.try_set(Some(failure.to_string()))),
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
                    Err(failure) => drop(error.try_set(Some(failure.to_string()))),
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
                <Button press=leave>{t.at("play.clean")}</Button>}.into_any()
        }}
    </Panel></main>}
    .into_any()
}

/// The earlier handoff binds the return address to this participant session. It is navigation
/// only: neither an event ID nor a URL authorizes organizer operations.
pub fn local_return(portal: Portal) -> Option<String> {
    let link = Kept::Tab.get(RETURN)?;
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

#[component]
pub fn Finish() -> impl IntoView {
    let portal = use_portal();
    let t = use_t();
    let Some(link) = Kept::Tab.get(RETURN) else {
        return ().into_any();
    };
    let Some((event, address)) = link.split_once(' ') else {
        return ().into_any();
    };
    let current = portal
        .session
        .with_untracked(|s| s.as_ref().is_some_and(|s| s.event_id == event));
    let own = if portal.config().in_page {
        address.starts_with("https://organizer.example/events#finish=")
    } else {
        local_return(portal).is_some()
    };
    if !portal.config().local_play || !current || !own {
        return ().into_any();
    }
    let address = address.to_owned();
    let label = if address.ends_with("/play") {
        "play.all_challenges"
    } else {
        "play.clean"
    };
    view!{<Button press=move |()|{portal.leave(); browser::open_here(&address);}>{t.at(label)}</Button>}.into_any()
}
