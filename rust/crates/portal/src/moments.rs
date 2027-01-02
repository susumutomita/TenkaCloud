//! The start and the end of the event: how long it is until then, and word of it when it comes.

use leptos::prelude::*;
use tenkacloud_core::js::parse_date;
use tenkacloud_ui::browser::{self, clock};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Badge, Notice, Tone};
use tenkacloud_ui::time::{self, local};

use crate::model::{Gate, Leaderboard};
use crate::state::{Portal, use_portal};

const MINUTE: i64 = 60_000;
/// How long before the end everybody hears of it.
const LATE: i64 = 10 * MINUTE;
/// Not everybody asks the server in the same moment.
const SPREAD: f64 = 3_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Unknown,
    Before,
    /// The time to start has come, and the server has not said yet that it did.
    Due,
    Playing,
    /// The last minutes.
    Late,
    Over,
}

/// What the server said last, and what the clock made of it since then.
fn phase(gate: Option<&Gate>, ends_at: Option<i64>, now: i64) -> Phase {
    match gate {
        None => Phase::Unknown,
        Some(Gate::ScoringNotStarted { starts_at, .. }) => {
            let starts_at = starts_at.as_deref().and_then(parse_date);
            if starts_at.is_some_and(|starts_at| starts_at <= now) {
                Phase::Due
            } else {
                Phase::Before
            }
        }
        Some(Gate::ScoringEnded) => Phase::Over,
        Some(Gate::Ok | Gate::ScoringLocked) => match ends_at.map(|ends_at| ends_at - now) {
            Some(..=0) => Phase::Over,
            Some(..=LATE) => Phase::Late,
            _ => Phase::Playing,
        },
    }
}

/// What there is to say when one phase follows another. Whoever opens the page later sees where
/// the event stands anyway.
fn word(before: Phase, after: Phase) -> Option<Phase> {
    use Phase::{Before, Due, Late, Over, Playing, Unknown};
    match (before, after) {
        (Unknown, _) => None,
        (Before | Due, Playing | Late) => Some(Playing),
        (Playing, Late) => Some(Late),
        (Before | Due | Playing | Late, Over) => Some(Over),
        _ => None,
    }
}

fn gate(portal: Portal) -> Option<Gate> {
    portal
        .view
        .with(|view| view.as_ref().map(|view| view.event_gate.clone()))
        .map(|gate| gate.unwrap_or(Gate::Ok))
}

/// When the event starts, if it has not.
fn starts_at(gate: Option<&Gate>) -> Option<i64> {
    let Some(Gate::ScoringNotStarted { starts_at, .. }) = gate else {
        return None;
    };
    parse_date(starts_at.as_deref()?)
}

fn badge(t: T, phase: Phase, starts_at: Option<i64>, ends_at: Option<i64>, now: i64) -> AnyView {
    let (tone, label, moment) = match phase {
        Phase::Before | Phase::Due => (Tone::Info, "countdown.starts_label", starts_at),
        Phase::Over => (Tone::Quiet, "countdown.ended_label", ends_at),
        _ if ends_at.is_some_and(|ends_at| ends_at - now <= 5 * MINUTE) => {
            (Tone::Bad, "countdown.last_5_min", ends_at)
        }
        _ => (Tone::Info, "countdown.remaining_label", ends_at),
    };
    if phase == Phase::Over {
        return view! { <Badge tone=tone>{t.text(label)}</Badge> }.into_any();
    }
    let left = moment.map(|moment| time::countdown(moment - now));
    left.map(|left| view! { <Badge tone=tone>{t.text(label)} " " {left}</Badge> })
        .into_any()
}

fn score(portal: Portal) -> String {
    portal.view.with(|view| {
        view.as_ref()
            .map_or("…".into(), |view| view.total_score.to_string())
    })
}

/// The time until the start or the end, at the top of every screen.
#[component]
pub fn Moments(
    /// Everything else that has to be seen wherever somebody has scrolled to.
    #[prop(into)]
    also: ViewFn,
) -> impl IntoView {
    let portal = use_portal();
    // Every refresh brings a new view. Only a change of kind may begin anew, or the word of the
    // end would be gone with the refresh that follows it.
    let own = Memo::new(move |_| {
        portal
            .view
            .with(|view| view.as_ref().is_some_and(|view| view.local_play))
    });
    move || {
        if own.get() {
            view! {<LocalMoments also=also.clone() />}.into_any()
        } else {
            view! {<EventMoments also=also.clone() />}.into_any()
        }
    }
}

#[component]
fn LocalMoments(#[prop(into)] also: ViewFn) -> impl IntoView {
    use leptos::task::spawn_local;
    use tenkacloud_ui::http::Call;
    use tenkacloud_ui::parts::Button;
    let t = use_t();
    let portal = use_portal();
    let now = clock(1000);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let left = Memo::new(move |_| {
        let own = portal
            .view
            .with(|view| view.as_ref()?.local_play_ends_at.clone());
        // In a page with the whole host in it, the event knows.
        let ends = own.or_else(|| {
            let board = |board: &Option<Leaderboard>| board.as_ref()?.ends_at.clone();
            portal.board.with(board)
        })?;
        Some(parse_date(&ends)? - now.get())
    });
    let in_page = portal.config().in_page;
    let extend = move |()| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match portal
                .api()
                .send::<serde_json::Value>(Call::post("portal/me/local-play/extend"))
                .await
            {
                Ok(_) => portal.refresh(),
                Err(_) => {
                    portal.refresh();
                    error.try_set(Some(t.text("play.action_failed")));
                }
            }
            busy.try_set(false);
        });
    };
    // From the ways into AWS it goes back to the problem, and only from there to the list.
    let router = tenkacloud_ui::router::use_router();
    let way_back = Memo::new(move |_| crate::access::is_here(&router.path()));
    let active = move || {
        portal
            .view
            .with(|view| view.as_ref().is_some_and(|v| !v.local_play_finished))
    };
    view! {<Show when=active><div class="own-clock">
        <div class="row apart way-back">
            {move || match way_back.get() {
                true => view! { <crate::access::Return /> }.into_any(),
                false => view! { <crate::play::Exit /> }.into_any(),
            }}
            {move ||left.get().map(|left|view!{<Badge tone=if left <= LATE {Tone::Warning} else {Tone::Info}>{t.at("play.remaining")} " " {time::countdown(left.max(0))}</Badge>})}
        </div>
        {move ||left.get().filter(|left|*left > 0 && *left <= LATE).map(|_|view!{<Notice tone=Tone::Warning>
            {t.at("play.ten_minutes")} {(!in_page).then(||view!{<Button off=busy press=extend>{t.at("play.extend")}</Button>})}
        </Notice>})}
        {move ||error.get().map(|why|view!{<Notice tone=Tone::Bad>{why}</Notice>})}
        <div class="toasts">{also.run()}</div>
    </div></Show>}
}

#[component]
fn EventMoments(#[prop(into)] also: ViewFn) -> impl IntoView {
    let t = use_t();
    let portal = use_portal();
    let now = clock(1000);
    let gate = Memo::new(move |_| gate(portal));
    let ends_at = Memo::new(move |_| {
        portal.board.with(|board| {
            let ends_at = board.as_ref()?.ends_at.as_deref()?;
            parse_date(ends_at)
        })
    });
    let phase =
        Memo::new(move |_| gate.with(|gate| phase(gate.as_ref(), ends_at.get(), now.get())));
    let said = RwSignal::new(None::<Phase>);
    Effect::new(move |before: Option<Phase>| {
        let after = phase.get();
        let before = before.unwrap_or(Phase::Unknown);
        if let Some(word) = word(before, after) {
            said.set(Some(word));
        }
        // The page would say what was true before, and the organizer may have moved the end.
        if before != Phase::Unknown && before != after {
            let wait = (js_sys::Math::random() * SPREAD) as i64;
            browser::after(wait, move || portal.refresh());
        }
        if after == Phase::Due {
            browser::every(10_000, move || portal.refresh());
        }
        after
    });
    let badge = move || {
        let starts_at = gate.with(|gate| starts_at(gate.as_ref()));
        badge(t, phase.get(), starts_at, ends_at.get(), now.get())
    };
    // The score changes with the refresh after the end. The same words again are no news.
    let word = Memo::new(move |_| {
        let said = said.get()?;
        // The end was moved, so this is not true any more.
        let is_true = match said {
            Phase::Playing => matches!(phase.get(), Phase::Playing | Phase::Late),
            said => phase.get() == said,
        };
        is_true.then(|| word_for(t, said, ends_at.get(), portal))
    });
    view! {
        <p class="countdown">{badge}</p>
        <div class="toasts">
            {move || {
                word.get()
                    .map(|(tone, title, about)| {
                        view! {
                            <Notice tone=tone title=title close=move |()| said.set(None)>
                                {about}
                            </Notice>
                        }
                    })
            }}
            {also.run()}
        </div>
    }
}

fn word_for(t: T, said: Phase, ends_at: Option<i64>, portal: Portal) -> (Tone, String, String) {
    match said {
        Phase::Late => (
            Tone::Warning,
            t.text("moments.late_header"),
            t.text("moments.late_body"),
        ),
        Phase::Over => (
            Tone::Info,
            t.text("moments.over_header"),
            t.fill("moments.over_body", [("score", score(portal))]),
        ),
        _ => {
            let about = match ends_at {
                Some(at) => {
                    let at = local(&tenkacloud_core::js::iso(at));
                    t.fill("moments.started_until", [("endsAt", at)])
                }
                None => t.text("moments.started_body"),
            };
            (Tone::Good, t.text("moments.started_header"), about)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::News;
    use crate::testing::screen;

    fn waiting(starts_at: Option<&str>) -> Gate {
        Gate::ScoringNotStarted {
            starts_at: starts_at.map(Into::into),
            held: false,
        }
    }

    #[test]
    fn the_clock_knows_what_the_page_does_not_yet() {
        let at = |text: &str| parse_date(text).expect("a time");
        let starts = "2026-01-01T10:00:00Z";
        let ends = Some(at("2026-01-01T11:00:00Z"));
        let before = waiting(Some(starts));
        assert_eq!(phase(None, ends, 0), Phase::Unknown);
        assert_eq!(phase(Some(&before), ends, at(starts) - 1), Phase::Before);
        assert_eq!(phase(Some(&before), ends, at(starts)), Phase::Due);
        // Nobody knows when.
        let unknown = waiting(None);
        assert_eq!(phase(Some(&unknown), ends, at(starts)), Phase::Before);
        let playing = |now: &str| phase(Some(&Gate::Ok), ends, at(now));
        assert_eq!(playing("2026-01-01T10:49:59Z"), Phase::Playing);
        assert_eq!(playing("2026-01-01T10:50:00Z"), Phase::Late);
        assert_eq!(playing("2026-01-01T11:00:00Z"), Phase::Over);
        assert_eq!(phase(Some(&Gate::Ok), None, i64::MAX), Phase::Playing);
        assert_eq!(phase(Some(&Gate::ScoringEnded), None, 0), Phase::Over);
    }

    #[test]
    fn says_once_what_became_different() {
        use Phase::{Before, Due, Late, Over, Playing, Unknown};
        // Whoever opens the page in the last minutes sees the clock.
        assert_eq!(word(Unknown, Late), None);
        assert_eq!(word(Before, Due), None);
        assert_eq!(word(Due, Playing), Some(Playing));
        // An event of a few minutes starts within its last ones.
        assert_eq!(word(Due, Late), Some(Playing));
        assert_eq!(word(Playing, Late), Some(Late));
        assert_eq!(word(Late, Playing), None);
        assert_eq!(word(Late, Over), Some(Over));
    }

    #[test]
    fn hears_with_the_news_that_the_event_changed() {
        let news = |starts_at: Option<&str>, items: usize| -> News {
            let item = json!({
                "notificationId": "n", "title": "T", "body": "B", "severity": "info",
                "occurredAt": "2026-01-01T00:00:00Z",
            });
            let answer = json!({
                "eventId": "e", "items": vec![item; items],
                "event": {
                    "status": "READY", "startsAt": starts_at, "endsAt": null,
                    "scoringLocked": false,
                },
            });
            serde_json::from_value(answer).expect("news")
        };
        let before = news(None, 0);
        assert!(news(Some("2026-01-01T10:00:00Z"), 0).is_other_than(&before));
        // A notice alone changes nothing else on the page.
        assert!(!news(None, 1).is_other_than(&before));
    }

    #[test]
    fn counts_down_to_what_comes_next() {
        screen(json!({ "problems": [] }), |shown| {
            let ends = Some(3_600_000);
            let say = |phase, now| badge(shown.t, phase, Some(60_000), ends, now).to_html();
            assert!(say(Phase::Before, 0).contains("開始まで"));
            assert!(say(Phase::Before, 0).contains("00:01:00"));
            assert!(say(Phase::Playing, 60_000).contains("00:59:00"));
            assert!(say(Phase::Late, 3_500_000).contains("ラスト 5\u{a0}分"));
            let over = say(Phase::Over, 9_000_000);
            assert!(over.contains("終了") && !over.contains("00:00"), "{over}");
            let word = Memo::new(move |_| word_for(shown.t, Phase::Over, ends, shown.portal));
            let (_, title, about) = word.get_untracked();
            assert_eq!(title, "競技が終了しました");
            assert!(about.contains(" 0\u{a0}点"), "{about}");
            // The last points come with the refresh after the end.
            shown.portal.view.update(|view| {
                view.as_mut().expect("a view").total_score = (-50).into();
            });
            let (_, _, about) = word.get_untracked();
            assert!(about.contains(" -50\u{a0}点"), "{about}");
        });
    }
}
