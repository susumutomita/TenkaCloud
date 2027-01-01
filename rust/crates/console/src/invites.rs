//! Organizer-only distribution of existing team links. No keys in the tab URL.
use crate::{
    event::is_event_id,
    model::Event,
    state::{Console, use_console},
};
use leptos::{ev, leptos_dom::helpers::window_event_listener, prelude::*, task::spawn_local};
use qrcode::{Color, QrCode};
use tenkacloud_ui::{
    browser,
    http::{Call, Failure, path},
    i18n::use_t,
    parts::{Button, Loading},
    router::use_router,
};

const PER_PAGE: usize = 8;

fn loopback(portal: &str) -> bool {
    let host = portal.split_once("://").map_or(portal, |(_, host)| host);
    matches!(host.split(':').next(), Some("localhost" | "127.0.0.1")) || host.starts_with("[::1]")
}

fn permitted(console: Console) -> bool {
    console.may_change() && console.team_keys() && !console.config().in_page
}

#[derive(Clone, PartialEq)]
struct Sheet {
    name: String,
    teams: Vec<(String, String)>,
}

fn sheet(event: &Event) -> Option<Sheet> {
    if event.local_play || event.teams.is_empty() {
        return None;
    }
    let teams = event
        .teams
        .iter()
        .map(|team| {
            let key = team.team_login_key.as_ref().filter(|s| !s.is_empty())?;
            Some((team.name().to_owned(), key.clone()))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Sheet {
        name: event.name.clone(),
        teams,
    })
}

/// What to show after an answer, or `None` to leave the screen as it is.
/// A lost connection says nothing about the keys, so the codes stay in front of the room.
/// A refusal does: whoever may no longer see them does not.
fn renewed(
    shown: Option<&Option<Sheet>>,
    answer: &Result<Event, Failure>,
) -> Option<Option<Sheet>> {
    let next = match answer {
        Ok(event) => sheet(event),
        Err(failure) if matches!(failure.status(), 401 | 403 | 404) => None,
        Err(_) if matches!(shown, Some(Some(_))) => return None,
        Err(_) => None,
    };
    (shown != Some(&next)).then_some(next)
}

#[component]
pub fn Distribution(id: String) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    if !permitted(console) {
        return ().into_any();
    }
    if loopback(&console.config().portal) {
        return view! {<p>{t.at("qr.lan")}</p>}.into_any();
    }
    let router = use_router();
    let id = StoredValue::new(id);
    let blocked = RwSignal::new(false);
    let open = move |mode: &str| {
        if let Some(tab) = browser::Tab::open() {
            blocked.set(false);
            tab.show(&router.address(&format!("/events/{}/{mode}", id.get_value())));
        } else {
            blocked.set(true);
        }
    };
    view! {
        <div class="invite-tools">
            <p>{t.at("qr.warning")}</p>
            <Button press=move |()|open("project")>{t.at("qr.show")}</Button>
            <Button press=move |()|open("print")>{t.at("qr.print")}</Button>
            {move ||blocked.get().then(||view!{<p role="alert">{t.at("qr.popup")}</p>})}
        </div>
    }
    .into_any()
}

#[component]
pub fn Invitations(id: String, print: bool) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let unavailable = move || view! {<p role="alert">{t.at("qr.unavailable")}</p>}.into_any();
    if !is_event_id(&id) || !permitted(console) || loopback(&console.config().portal) {
        return unavailable();
    }
    let id = StoredValue::new(id);
    let data = RwSignal::new(None::<Option<Sheet>>);
    let busy = RwSignal::new(false);
    let refresh = move || {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        let call = Call::get(path(["events", &id.get_value()])).query("withTeamLoginKeys", "true");
        spawn_local(async move {
            let answer = console.send::<Event>(call).await;
            if busy.try_set(false).is_some() {
                return;
            }
            let next = data.with_untracked(|shown| renewed(shown.as_ref(), &answer));
            if let Some(next) = next {
                data.set(Some(next));
            }
        });
    };
    Effect::new(move || {
        refresh();
        browser::every(3000, refresh);
        let focus = window_event_listener(ev::focus, move |_| refresh());
        on_cleanup(move || focus.remove());
    });
    let printed = StoredValue::new(false);
    (move || match data.get() {
        None => view! { <Loading text=t.at("event_detail.loading_spinner") /> }.into_any(),
        Some(None) => unavailable(),
        Some(Some(content)) if print => {
            if !printed.get_value() {
                printed.set_value(true);
                browser::after(100, browser::print);
            }
            let cards = content
                .teams
                .into_iter()
                .map(move |(name, key)| {
                    let config = console.config();
                    let code = qr(&config.invite(&key));
                    view! {
                        <section>
                            {code}
                            <div>
                                <h2>{name}</h2>
                                <p>{config.portal}</p>
                                <code>{key}</code>
                                <p>{t.at("qr.private")}</p>
                            </div>
                        </section>
                    }
                })
                .collect_view();
            view! {
                <p class="invite-paper-hint">{t.at("qr.print_hint")}</p>
                <main class="invite-paper">{cards}</main>
            }
            .into_any()
        }
        Some(Some(content)) => view! { <Slides content=content /> }.into_any(),
    })
    .into_any()
}

#[component]
fn Slides(content: Sheet) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let pages = content.teams.len().div_ceil(PER_PAGE);
    let teams = StoredValue::new(content.teams);
    let page = RwSignal::new(0usize);
    let zoom = RwSignal::new(None::<usize>);
    let turn = move |forward: bool| {
        zoom.set(None);
        page.update(|n| {
            *n = if forward {
                (*n + 1).min(pages - 1)
            } else {
                n.saturating_sub(1)
            }
        });
    };
    Effect::new(move || {
        let listener =
            window_event_listener(ev::keydown, move |event| match event.key().as_str() {
                "ArrowLeft" => turn(false),
                "ArrowRight" => turn(true),
                "Escape" => zoom.set(None),
                _ => (),
            });
        on_cleanup(move || listener.remove());
    });
    let cards = move || {
        let start = page.get() * PER_PAGE;
        let selected = zoom.get();
        teams.with_value(|teams| {
            teams
                .iter()
                .skip(start)
                .take(PER_PAGE)
                .enumerate()
                .filter(|(i, _)| selected.is_none_or(|n| n == *i))
                .map(|(i, (name, key))| {
                    let code = qr(&console.config().invite(key));
                    let toggle = move |_| zoom.set(if selected.is_some() { None } else { Some(i) });
                    view! {
                        <button type="button" on:click=toggle>
                            <strong>{name.clone()}</strong>
                            {code}
                        </button>
                    }
                })
                .collect_view()
        })
    };
    view! {
        <main class="invite-stage" class:enlarged=move ||zoom.get().is_some()>
            <header><strong>{content.name}</strong><span>{t.at("qr.read")}</span>
                <nav>
                    <button aria-label=t.at("qr.back") disabled=move ||page.get()==0 on:click=move |_|turn(false)>"←"</button>
                    <span aria-live="polite">{move ||format!("{} / {pages}",page.get()+1)}</span>
                    <button aria-label=t.at("qr.next") disabled=move ||page.get()+1==pages on:click=move |_|turn(true)>"→"</button>
                </nav>
            </header>
            <div>{cards}</div>
        </main>
    }
}

fn qr(link: &str) -> AnyView {
    let Ok(code) = QrCode::new(link.as_bytes()) else {
        return view! {<p>{use_t().at("qr.unavailable")}</p>}.into_any();
    };
    let width = code.width();
    let mut path = String::new();
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == Color::Dark {
                path.push_str(&format!("M{} {}h1v1h-1z", x + 4, y + 4));
            }
        }
    }
    let view_box = format!("0 0 {0} {0}", width + 8);
    view! {
        <svg viewBox=view_box width="300" height="300" shape-rendering="crispEdges">
            <rect width="100%" height="100%" fill="white"/>
            <path d=path fill="black"/>
        </svg>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{event, screen, screen_of};
    use serde_json::json;

    #[test]
    fn only_distribute_complete_team_keys_for_hosted_events() {
        let mut cup = event(json!({}));
        assert!(sheet(&cup).is_none());
        for team in &mut cup.teams {
            team.team_login_key = Some("synthetic".into());
        }
        let cards = sheet(&cup).unwrap();
        assert_eq!(cards.teams[0].0, "Red");
        assert_eq!(cards.teams[1].0, "team-2");
        cup.teams[0].team_login_key = Some("replacement".into());
        assert_ne!(sheet(&cup).unwrap().teams, cards.teams);
        cup.local_play = true;
        assert!(sheet(&cup).is_none());
    }

    #[test]
    fn a_lost_connection_keeps_the_codes_and_a_refusal_removes_them() {
        let mut cup = event(json!({}));
        for team in &mut cup.teams {
            team.team_login_key = Some("synthetic".into());
        }
        let refused = |status| {
            Err(Failure::Refused {
                status,
                body: json!(null),
                text: String::new(),
            })
        };
        let lost = Err(Failure::Unreachable(String::new()));
        let shown = Some(sheet(&cup));
        assert!(renewed(shown.as_ref(), &lost).is_none());
        assert!(renewed(shown.as_ref(), &refused(503)).is_none());
        assert!(renewed(shown.as_ref(), &refused(429)).is_none());
        assert!(renewed(shown.as_ref(), &refused(403)) == Some(None));
        assert!(renewed(None, &lost) == Some(None));
        assert!(renewed(shown.as_ref(), &Ok(cup.clone())).is_none());
        assert!(renewed(Some(&None), &Ok(cup)) == Some(shown.flatten()));
    }

    #[test]
    fn distribution_requires_an_organizer_and_a_reachable_portal() {
        screen(|s| {
            let page = view! {<Distribution id="example".to_owned()/>}.to_html();
            assert!(page.contains("--lan"));
            s.console.session.set(None);
            assert!(!permitted(s.console));
        });
        screen_of(|c| c.in_page = true, |s| assert!(!permitted(s.console)));
        assert!(!loopback("https://example.invalid"));
    }

    #[test]
    fn slides_show_only_eight_names_and_codes_without_key_text() {
        screen(|_| {
            let teams = (0..40)
                .map(|i| (format!("Team-{i:02}"), format!("synthetic-key-{i}")))
                .collect();
            let page = view! {<Slides content=Sheet{name:"Test".into(),teams}/>}.to_html();
            assert_eq!(page.matches("<svg").count(), 8);
            assert!(page.contains("1 / 5") && page.contains("Team-07"));
            assert!(!page.contains("Team-08") && !page.contains("synthetic-key"));
        });
    }
}
