//! Search and card controls for the playable catalog.
use crate::browser::Kept;
use crate::i18n::use_t;
use crate::parts::{Button, Field, Kind, Line, Several};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

pub const PLAY: &str = "card.play";
pub const SOLVED: &str = "card.solved";

pub fn difficulty_and_time(
    t: crate::i18n::T,
    difficulty: u64,
    duration: String,
) -> Vec<(crate::parts::Tone, String)> {
    use crate::parts::Tone;
    let level = t.difficulty(difficulty);
    let mut badges = vec![(
        Tone::Quiet,
        t.fill("card.badge_difficulty", [("label", level)]),
    )];
    if !duration.is_empty() {
        badges.push((
            Tone::Quiet,
            t.fill("card.badge_duration", [("duration", duration)]),
        ));
    }
    badges
}

pub fn in_english(duration: &str) -> Option<String> {
    let time = duration.split('（').next()?;
    let time = time.replace('約', "about ").replace('〜', "–");
    let time = time.replace('分', " minutes").replace("  ", " ");
    let plain = |letter: char| letter.is_ascii() || letter == '–';
    time.chars().all(plain).then_some(time)
}

/// What to look for in the catalog. Nothing chosen asks for nothing.
#[derive(Clone, Copy, Default)]
pub struct Search {
    pub text: RwSignal<String>,
    pub category: RwSignal<String>,
    pub difficulties: RwSignal<Vec<String>>,
    pub scorings: RwSignal<Vec<String>>,
    pub themes: RwSignal<Vec<String>>,
    /// All of the themes, not only one of them.
    pub every_theme: RwSignal<bool>,
}

pub struct SearchItem<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub summary: &'a str,
    pub tags: &'a [String],
    pub category: &'a str,
    pub difficulty: u64,
    pub scoring: &'a str,
}

impl Search {
    pub fn clear(self) {
        self.text.update(String::clear);
        self.category.update(String::clear);
        for chosen in [self.difficulties, self.scorings, self.themes] {
            chosen.update(Vec::clear);
        }
        self.every_theme.set(false);
    }

    pub fn is_active(self) -> bool {
        let chosen = [self.difficulties, self.scorings, self.themes];
        self.text.with(|text| !text.trim().is_empty())
            || !self.category.with(String::is_empty)
            || chosen.iter().any(|chosen| !chosen.with(Vec::is_empty))
    }

    pub fn matches(self, item: SearchItem<'_>) -> bool {
        let one_of = |chosen: RwSignal<Vec<String>>, value: &str| {
            chosen.with(|chosen| chosen.is_empty() || chosen.iter().any(|one| one == value))
        };
        let tagged = self.themes.with(|wanted| {
            let mut found = wanted.iter().map(|theme| item.tags.contains(theme));
            if self.every_theme.get() {
                found.all(|found| found)
            } else {
                wanted.is_empty() || found.any(|found| found)
            }
        });
        let category = self
            .category
            .with(|value| value.is_empty() || value == item.category);
        let wanted = self.text.with(|text| text.trim().to_lowercase());
        tagged
            && category
            && one_of(self.difficulties, &item.difficulty.to_string())
            && one_of(self.scorings, item.scoring)
            && (wanted.is_empty()
                || [item.id, item.name, item.summary, &item.tags.join(" ")]
                    .join(" ")
                    .to_lowercase()
                    .contains(&wanted))
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Filters {
    themes: Vec<String>,
    difficulties: Vec<String>,
    every_theme: bool,
    text: String,
    battle: bool,
}
const FILTERS: &str = "TenkaCloud.play.filters";

pub fn play_search() -> Search {
    let search = Search::default();
    let saved = Kept::Tab
        .get(FILTERS)
        .and_then(|saved| serde_json::from_str::<Filters>(&saved).ok())
        .unwrap_or_default();
    search.themes.set(saved.themes);
    search.difficulties.set(saved.difficulties);
    search.every_theme.set(saved.every_theme);
    search.text.set(saved.text);
    search.category.set(if saved.battle {
        "Battle".into()
    } else {
        String::new()
    });
    Effect::new(move |_| {
        let data = Filters {
            themes: search.themes.get(),
            difficulties: search.difficulties.get(),
            every_theme: search.every_theme.get(),
            text: search.text.get(),
            battle: search.category.with(|category| category == "Battle"),
        };
        if let Ok(data) = serde_json::to_string(&data) {
            Kept::Tab.set(FILTERS, &data);
        }
    });
    search
}

#[component]
pub fn PlayFilters(search: Search, themes: Signal<Vec<(String, usize)>>) -> impl IntoView {
    let t = use_t();
    let tag_options = Signal::derive(move || {
        themes
            .get()
            .into_iter()
            .map(|(name, count)| {
                let hint = t.fill("card.tag_facet_count", [("count", count.to_string())]);
                (name.clone(), name, hint)
            })
            .collect::<Vec<_>>()
    });

    let levels = Signal::derive(move || {
        (1..=5)
            .map(|level| {
                let name = format!("{level} ({})", t.difficulty(level));
                (level.to_string(), name, String::new())
            })
            .collect::<Vec<_>>()
    });
    let more = RwSignal::new(false);
    let theme_hint = Signal::derive(move || {
        t.text(if search.every_theme.get() {
            "card.tag_placeholder_and"
        } else {
            "card.tag_placeholder_or"
        })
    });
    let toggle = move |()| more.update(|open| *open = !*open);
    let mode = move || {
        let key = if search.every_theme.get() {
            "card.tag_match_and_button"
        } else {
            "card.tag_match_or_button"
        };
        let change = move |()| search.every_theme.update(|all| *all = !*all);
        search.themes.with(|tags| tags.len() > 1).then(|| {
            view! {
                <Button press=change>{t.text(key)}</Button>
            }
        })
    };
    let category = move |value: &'static str, key: &'static str| {
        let selected = move || search.category.with(|current| current == value).to_string();
        view! {
            <button type="button" class="chip" aria-pressed=selected
                on:click=move |_|search.category.set(value.to_owned())>
                {t.at(key)}
            </button>
        }
    };
    let clear = move || {
        search.is_active().then(||view!{
        <div><Button press=move |()|search.clear()>{t.at("card.clear_filter")}</Button></div>
    })
    };
    view! {
        <div class="play-search stack xs">
            <div class="row">
                <Line text=search.text kind="search" label=t.text("card.search")
                    example=t.at("card.search_placeholder") />
                {category("", "card.all_filter")}
                {category("Battle", "card.battle")}
            </div>
            <div class="filter-toggle">
                <Button kind=Kind::Plain press=toggle>{t.at("card.filters")}</Button>
            </div>
            <div class="fields catalog-filters" class:expanded=move ||more.get()>
                <Field label=t.at("card.theme_label")>
                    <Several options=tag_options chosen=search.themes empty=theme_hint />
                    {mode}
                </Field>
                <Field label=t.at("card.difficulty_label")>
                    <Several options=levels chosen=search.difficulties
                        empty=t.at("card.difficulty_placeholder") />
                </Field>
            </div>
            {clear}
        </div>
    }
}
