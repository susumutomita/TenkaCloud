//! A picture of the result, made in the browser alone.

use leptos::prelude::*;
use leptos::task::spawn_local;
use tenkacloud_core::js::{iso, parse_date};
use tenkacloud_ui::browser::{save, window};
use tenkacloud_ui::i18n::{Locale, use_t};
use tenkacloud_ui::parts::{Button, Kind, Notice, Panel, Tone};
use tenkacloud_ui::points::Points;
use tenkacloud_ui::time::now;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::model::Leaderboard;
use crate::state::use_portal;

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 630;
const FONT: &str = "ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', \
    'Hiragino Sans', 'Yu Gothic', 'Noto Sans JP', 'Noto Sans CJK JP', 'Apple Color Emoji', \
    'Segoe UI Emoji', 'Noto Color Emoji', sans-serif";

/// Only what everybody can see on the scoreboard.
#[derive(Clone, Debug, PartialEq)]
struct Card {
    event: String,
    team: String,
    rank: u64,
    score: Points,
    completed: u64,
    total: u64,
    is_final: bool,
}

/// A name in one line, without anything that could change the direction of what follows.
fn plain(text: &str) -> String {
    let hidden = |character: char| {
        matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            || (character.is_control() && !character.is_whitespace())
            || matches!(character, '\u{fffe}' | '\u{ffff}')
    };
    let text: String = text.chars().filter(|it| !hidden(*it)).collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short(text: &str, longest: usize) -> String {
    if text.chars().count() <= longest {
        return text.to_owned();
    }
    let start: String = text.chars().take(longest - 1).collect();
    format!("{start}…")
}

/// The first size whose limit is not passed.
fn size(length: usize, sizes: &[(usize, u32)], otherwise: u32) -> u32 {
    let size = sizes.iter().find(|(limit, _)| length <= *limit);
    size.map_or(otherwise, |(_, size)| *size)
}

/// The size at which a text has room. A letter takes about six tenths of its size, and one of
/// Japanese all of it.
fn fitting(text: &str, largest: u32, widest: u32) -> u32 {
    let tenths: u32 = text
        .chars()
        .map(|letter| if letter.is_ascii() { 6 } else { 10 })
        .sum();
    largest.min((widest * 10).checked_div(tenths).unwrap_or(largest))
}

/// Squeezes a number that would run into the next column. How wide it gets depends on the fonts
/// of the computer, so this rather squeezes too early.
fn squeezed(text: &str, size: u32, widest: u32) -> String {
    let length = u32::try_from(text.len()).unwrap_or(u32::MAX);
    if length.saturating_mul(size).saturating_mul(3) / 4 <= widest {
        return String::new();
    }
    format!(r#" textLength="{widest}" lengthAdjust="spacingAndGlyphs""#)
}

impl Card {
    fn of(board: &Leaderboard, event: &str, now: i64) -> Option<Self> {
        let mine = board.mine().filter(|_| !board.scoreboard_frozen)?;
        let (event, team) = (plain(event), plain(&mine.team_name));
        let ends_at = board.ends_at.as_deref().and_then(parse_date);
        (!event.is_empty() && !team.is_empty() && mine.rank > 0).then_some(Self {
            event,
            team,
            rank: mine.rank,
            score: mine.score,
            completed: mine.completed_problems,
            total: mine.total_problems,
            is_final: ends_at.is_some_and(|ends_at| ends_at <= now),
        })
    }

    fn picture(&self, now: i64, locale: Locale) -> String {
        let Self {
            rank,
            score,
            completed,
            total,
            ..
        } = self;
        let written = |text: &str| html_escape(text);
        // A team may choose 40 characters, and its own picture has all of them.
        let (event, team) = (short(&self.event, 44), short(&self.team, 40));
        let state = match (locale, self.is_final) {
            (Locale::Ja, true) => "最終結果",
            (Locale::Ja, false) => "途中経過",
            (Locale::En, true) => "FINAL RESULT",
            (Locale::En, false) => "LIVE RESULT",
        };
        let [score_label, rank_label, progress_label, made_label] = match locale {
            Locale::Ja => ["スコア", "順位", "解いた問題", "作った時刻"],
            Locale::En => ["SCORE", "RANK", "SOLVED", "MADE"],
        };
        let event_size = fitting(&event, 27, 820);
        let team_size = fitting(&team, 52, 1080);
        let (event, team) = (written(&event), written(&team));
        let points = score.to_string();
        let points_size = size(points.len(), &[(5, 124), (7, 104), (10, 84)], 68);
        let points_width = squeezed(&points, points_size, 460);
        let place = match locale {
            Locale::Ja => format!("{rank} 位"),
            Locale::En => format!("#{rank}"),
        };
        let place_size = size(place.chars().count(), &[(4, 104), (6, 84)], 64);
        let place_width = squeezed(&place, place_size, 260);
        let done = (completed * 1060)
            .checked_div(*total)
            .unwrap_or(0)
            .min(1060);
        let made = iso(now).replace('T', " ");
        let made = made.get(..16).unwrap_or_default();
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="{FONT}">
<defs>
<linearGradient id="background" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#07111f"/><stop offset="0.58" stop-color="#0c2440"/><stop offset="1" stop-color="#12365a"/></linearGradient>
<linearGradient id="progress" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#4fd1c5"/><stop offset="1" stop-color="#67e8f9"/></linearGradient>
</defs>
<rect width="1200" height="630" rx="32" fill="url(#background)"/>
<circle cx="1070" cy="40" r="250" fill="#2dd4bf" opacity="0.08"/>
<circle cx="1120" cy="600" r="190" fill="#38bdf8" opacity="0.08"/>
<rect x="56" y="48" width="238" height="50" rx="25" fill="#ffffff" opacity="0.1"/>
<text x="78" y="82" fill="#e6f7ff" font-size="25" font-weight="700" letter-spacing="1.5">TENKACLOUD</text>
<rect x="930" y="48" width="214" height="50" rx="25" fill="#0f766e" opacity="0.95"/>
<text x="1037" y="81" text-anchor="middle" fill="#ecfeff" font-size="20" font-weight="800" letter-spacing="1.2">{state}</text>
<text x="60" y="158" fill="#9bd8f4" font-size="{event_size}" font-weight="600">{event}</text>
<text x="60" y="226" fill="#ffffff" font-size="{team_size}" font-weight="800">{team}</text>
<line x1="60" y1="268" x2="1140" y2="268" stroke="#d6f1ff" stroke-opacity="0.18"/>
<g fill="#89b9d4" font-size="22" font-weight="700" letter-spacing="1"><text x="60" y="330">{score_label}</text><text x="570" y="330">{rank_label}</text><text x="880" y="330">{progress_label}</text></g>
<text x="60" y="445" fill="#ffffff" font-size="{points_size}" font-weight="800"{points_width}>{points}</text>
<text x="570" y="435" fill="#d9f99d" font-size="{place_size}" font-weight="800"{place_width}>{place}</text>
<text x="880" y="421" fill="#ffffff" font-size="72" font-weight="800">{completed}<tspan fill="#7fb4cf" font-size="38"> / {total}</tspan></text>
<rect x="60" y="500" width="1060" height="18" rx="9" fill="#ffffff" opacity="0.13"/>
<rect x="60" y="500" width="{done}" height="18" rx="9" fill="url(#progress)"/>
<text x="60" y="575" fill="#7fb4cf" font-size="19" font-weight="600">{made_label}: {made} UTC</text>
<text x="1140" y="575" text-anchor="end" fill="#b8e5f7" font-size="21" font-weight="700">Learn · Play · Prove</text>
</svg>"##
        )
    }

    fn file_name(&self, now: i64) -> String {
        let letters = |character: char| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                ' '
            }
        };
        let words: String = self.team.chars().map(letters).collect();
        let words = words.split_whitespace().collect::<Vec<_>>().join("-");
        let words = if words.is_empty() { "team" } else { &*words };
        let state = if self.is_final { "final" } else { "live" };
        let at: String = iso(now).chars().filter(|it| !"-:".contains(*it)).collect();
        let at = at.split('.').next().unwrap_or_default();
        let words = words.get(..48).unwrap_or(words).trim_end_matches('-');
        format!("tenkacloud-{words}-{state}-{at}Z.png")
    }
}

fn html_escape(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    text.replace('>', "&gt;").replace('"', "&quot;")
}

fn address(picture: &str) -> String {
    let bytes = url::form_urlencoded::byte_serialize(picture.as_bytes());
    let encoded: String = bytes.collect();
    // The encoding of forms writes a space in its own way.
    format!(
        "data:image/svg+xml;charset=utf-8,{}",
        encoded.replace('+', "%20")
    )
}

/// The browser itself draws the picture as an image file.
async fn draw(name: &str, picture: &str) -> Result<web_sys::File, JsValue> {
    let nothing = || JsValue::from_str("no picture");
    let image = web_sys::HtmlImageElement::new()?;
    image.set_src(&address(picture));
    JsFuture::from(image.decode()).await?;
    let document = window()
        .and_then(|window| window.document())
        .ok_or_else(nothing)?;
    let canvas: web_sys::HtmlCanvasElement = document.create_element("canvas")?.unchecked_into();
    canvas.set_width(WIDTH);
    canvas.set_height(HEIGHT);
    let context = canvas.get_context("2d")?.ok_or_else(nothing)?;
    let context: web_sys::CanvasRenderingContext2d = context.unchecked_into();
    context.draw_image_with_html_image_element(&image, 0.0, 0.0)?;
    let drawn = js_sys::Promise::new(&mut |done, failed| {
        if let Err(why) = canvas.to_blob(&done) {
            let _ = failed.call1(&JsValue::NULL, &why);
        }
    });
    let blob = JsFuture::from(drawn).await?;
    if blob.is_null() {
        return Err(nothing());
    }
    let options = web_sys::FilePropertyBag::new();
    options.set_type("image/png");
    let parts = js_sys::Array::of1(&blob);
    web_sys::File::new_with_blob_sequence_and_options(&parts, name, &options)
}

fn shared(file: &web_sys::File) -> web_sys::ShareData {
    let shared = web_sys::ShareData::new();
    shared.set_title("TenkaCloud Result Card");
    shared.set_files(&js_sys::Array::of1(file));
    shared
}

/// Whether this browser hands files to other programs. Older ones do not even have the question.
fn can_share() -> bool {
    let Some(window) = window() else {
        return false;
    };
    let navigator = window.navigator();
    let has = |name: &str| {
        js_sys::Reflect::get(&navigator, &name.into()).is_ok_and(|found| found.is_function())
    };
    if !has("share") || !has("canShare") {
        return false;
    }
    let options = web_sys::FilePropertyBag::new();
    options.set_type("image/png");
    let parts = js_sys::Array::of1(&"".into());
    let probe = web_sys::File::new_with_str_sequence_and_options(&parts, "a.png", &options);
    probe.is_ok_and(|probe| navigator.can_share_with_data(&shared(&probe)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    Share,
    Save,
}

#[component]
pub fn ResultCard() -> impl IntoView {
    let (portal, t) = (use_portal(), use_t());
    let event = t.at(portal.config().title());
    let card = Memo::new(move |_| {
        portal
            .board
            .with(|board| Card::of(board.as_ref()?, &event.read(), now()))
    });
    let is_there = Memo::new(move |_| card.with(Option::is_some));
    view! {
        <Show when=move || is_there.get()>
            <Drawn card=card />
        </Show>
    }
}

#[component]
fn Drawn(card: Memo<Option<Card>>) -> impl IntoView {
    let t = use_t();
    // The picture and its name, renewed only when it shows something else.
    let made = Memo::new(move |_| {
        let (card, now) = (card.get()?, now());
        let file = card.file_name(now);
        Some((card.picture(now, t.locale()), file))
    });
    let ready = RwSignal::new_local(None::<web_sys::File>);
    let work = RwSignal::new(None::<Work>);
    let said = RwSignal::new(None::<Result<&'static str, ()>>);
    Effect::new(move || {
        made.track();
        ready.set(None);
    });
    // What was drawn in the meantime can already be old.
    let prepare = async move || {
        let wanted = made.get_untracked()?;
        let file = match draw(&wanted.1, &wanted.0).await {
            Ok(file) => file,
            Err(_) => {
                said.try_set(Some(Err(())));
                return None;
            }
        };
        let current = made.try_get_untracked().flatten();
        (current.as_ref() == Some(&wanted)).then(|| {
            ready.set(Some(file.clone()));
            file
        })
    };
    let start = move |of: Work| {
        let free = work.with_untracked(Option::is_none);
        if free {
            work.set(Some(of));
            said.set(None);
        }
        free
    };
    let keep = move |()| {
        if !start(Work::Save) {
            return;
        }
        spawn_local(async move {
            let file = match ready.get_untracked() {
                Some(file) => Some(file),
                None => prepare().await,
            };
            if let Some(file) = file {
                let kept = save(&file.name(), &file);
                let kept = if kept {
                    Ok("result_card.download_success")
                } else {
                    Err(())
                };
                let _ = said.try_set(Some(kept));
            }
            let _ = work.try_set(None);
        });
    };
    // A browser shares only right after a click, so the picture has to be ready by then.
    let share = move |()| {
        if !start(Work::Share) {
            return;
        }
        let Some(file) = ready.get_untracked() else {
            spawn_local(async move {
                prepare().await;
                let _ = work.try_set(None);
            });
            return;
        };
        let promise = window().map(|window| window.navigator().share_with_data(&shared(&file)));
        spawn_local(async move {
            let answer = match promise {
                Some(promise) => JsFuture::from(promise).await,
                None => Err(JsValue::NULL),
            };
            let cancelled = |why: &JsValue| {
                let name = js_sys::Reflect::get(why, &"name".into());
                name.is_ok_and(|name| name.as_string().as_deref() == Some("AbortError"))
            };
            let _ = match answer {
                Ok(_) => said.try_set(Some(Ok("result_card.share_success"))),
                Err(why) if cancelled(&why) => None,
                Err(_) => said.try_set(Some(Err(()))),
            };
            let _ = work.try_set(None);
        });
    };
    let answer = move || {
        said.get().map(|said| match said {
            Ok(text) => view! { <Notice tone=Tone::Good>{t.text(text)}</Notice> }.into_any(),
            Err(()) => view! {
                <Notice tone=Tone::Bad title=t.at("result_card.error_header")>
                    {t.at("result_card.error_body")}
                </Notice>
            }
            .into_any(),
        })
    };
    let picture = move || {
        let source = address(&made.get()?.0);
        let card = card.get()?;
        let values = [
            ("eventTitle", card.event),
            ("teamName", card.team),
            ("rank", card.rank.to_string()),
            ("score", card.score.to_string()),
            ("completed", card.completed.to_string()),
            ("total", card.total.to_string()),
        ];
        let text = t.fill("result_card.preview_alt", values);
        Some(view! {
            <img class="result" src=source alt=text width=WIDTH height=HEIGHT draggable="false" />
        })
    };
    let note = move || {
        let is_final = card.with(|card| card.as_ref().is_some_and(|card| card.is_final));
        t.text(if is_final {
            "result_card.final_note"
        } else {
            "result_card.live_note"
        })
    };
    let is_ready = move || ready.with(Option::is_some);
    let hint = move || {
        let waits = is_ready() && work.with(Option::is_none) && said.with(Option::is_none);
        waits.then(
            || view! { <p role="status" class="small">{t.at("result_card.prepared_hint")}</p> },
        )
    };
    let busy = move |with: Work| Signal::derive(move || work.get() == Some(with));
    let off = move |with: Work| Signal::derive(move || work.get().is_some_and(|it| it != with));
    let sharing = can_share();
    let share_text = move || {
        t.text(if is_ready() {
            "result_card.share_button"
        } else {
            "result_card.prepare_button"
        })
    };
    view! {
        <Panel title=t.at("result_card.title") about=t.at("result_card.description")>
            {answer}
            {sharing.then_some(hint)}
            {picture}
            <p class="faint small">{note}</p>
            <div class="row go">
                {sharing
                    .then(|| {
                        view! {
                            <Button
                                kind=Kind::Primary
                                busy=busy(Work::Share)
                                off=off(Work::Share)
                                press=share
                            >
                                {share_text}
                            </Button>
                        }
                    })}
                <Button busy=busy(Work::Save) off=off(Work::Save) press=keep>
                    {t.at("result_card.download_button")}
                </Button>
            </div>
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn board(added: serde_json::Value) -> Leaderboard {
        let mut board = json!({ "eventId": "e", "entries": [{
            "rank": 2, "teamId": "t", "teamName": "  A <b>\u{202e}\n team", "score": -5,
            "completedProblems": 1, "totalProblems": 4, "isMyTeam": true,
        }] });
        let added = added.as_object().expect("an object").clone();
        board.as_object_mut().expect("an object").extend(added);
        serde_json::from_value(board).expect("a board")
    }

    const NOW: i64 = 1_900_000_000_123;

    #[test]
    fn draws_the_place_of_the_team() {
        let card = Card::of(&board(json!({})), "My event", NOW).expect("a card");
        let picture = card.picture(NOW, Locale::En);
        assert!(picture.contains(">A &lt;b&gt; team<"), "{picture}");
        assert!(
            picture.contains(">#2<") && picture.contains(">-5<"),
            "{picture}"
        );
        assert!(picture.contains(r#"width="265""#), "{picture}");
        assert!(picture.contains("MADE: 2030-03-17 17:46 UTC"), "{picture}");
        assert_eq!(
            card.file_name(NOW),
            "tenkacloud-a-b-team-live-20300317T174640Z.png"
        );
        assert!(address(&picture).contains("My%20event"));
    }

    #[test]
    fn is_final_after_the_end_and_absent_while_frozen() {
        let ended = board(json!({ "endsAt": iso(NOW - 1) }));
        assert!(Card::of(&ended, "e", NOW).is_some_and(|card| card.is_final));
        let frozen = board(json!({ "scoreboardFrozen": true }));
        assert_eq!(Card::of(&frozen, "e", NOW), None);
        assert_eq!(Card::of(&board(json!({ "entries": [] })), "e", NOW), None);
    }

    #[test]
    fn keeps_long_values_inside_their_columns() {
        assert_eq!(short(&"あ".repeat(50), 28).chars().count(), 28);
        assert!(squeezed("-1234567890123", 68, 460).contains("460"));
        assert_eq!(squeezed("1234", 124, 460), "");
    }
}
