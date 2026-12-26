//! One or several of many, from a list that opens below a button.

use leptos::prelude::*;

use super::fields::{fresh, named};
use super::popup::Popup;
use super::{Icon, classes};
use crate::cloudscape as cs;
use crate::cloudscape::svg;
use crate::i18n::use_t;

fn when(so: bool, class: &'static str) -> &'static str {
    if so { class } else { "" }
}

/// A value, its text and what is said below it.
type Entry = (String, String, String);

/// The text of an entry in a list or in a token.
fn told(text: String, about: String, lit: bool) -> AnyView {
    let lit = when(lit, cs::option::HIGHLIGHTED);
    let about = (!about.is_empty()).then(|| {
        view! {
            <span class=classes([cs::option::DESCRIPTION, lit])>
                <span>{about}</span>
            </span>
        }
    });
    view! {
        <span class=classes([cs::option::OPTION, lit])>
            <span class=cs::option::CONTENT>
                <span class=cs::option::LABEL_CONTENT>
                    <span class=cs::option::LABEL>
                        <span>{text}</span>
                    </span>
                </span>
                {about}
            </span>
        </span>
    }
    .into_any()
}

/// What a list to choose from is made of.
#[derive(Clone, Copy)]
struct Offer {
    popup: Popup,
    entries: Signal<Vec<Entry>>,
    /// Whether one of these values is chosen.
    has: Callback<String, bool>,
    /// Does what a press on the entry in this place does.
    take: Callback<usize>,
    /// Any number of them can be chosen.
    several: bool,
}

/// The entries of an open list.
fn list(offer: Offer, id: StoredValue<String>) -> AnyView {
    let popup = offer.popup;
    let entry = move |(place, (value, text, about)): (usize, Entry)| {
        let on = Signal::derive(move || offer.has.run(value.clone()));
        let lit = Memo::new(move |_| popup.here.get() == Some(place));
        let class = move || {
            classes([
                cs::selectable_item::SELECTABLE_ITEM,
                when(lit.get(), cs::selectable_item::HIGHLIGHTED),
                when(on.get() && !offer.several, cs::selectable_item::SELECTED),
                when(
                    lit.get() && popup.by_key.get(),
                    cs::selectable_item::IS_KEYBOARD,
                ),
                when(offer.several, cs::selectable_item::INTERACTIVEGROUPS),
                cs::selectable_item::VISUAL_REFRESH,
            ])
        };
        let tick = offer.several.then(|| {
            view! {
                <div class=cs::select::parts::CHECKBOX>{super::fields::tick(on, Signal::stored(false))}</div>
            }
        });
        view! {
            <div
                class=class
                role="option"
                id=format!("{}-{place}", id.get_value())
                data-place=place
                aria-selected=move || if on.get() { "true" } else { "false" }
                on:mousemove=move |_| {
                    if popup.here.get_untracked() != Some(place) {
                        popup.by_key.set(false);
                        popup.here.set(Some(place));
                    }
                }
                on:click=move |_| offer.take.run(place)
            >
                <div class=cs::selectable_item::SELECTABLE_ITEM_CONTENT>
                    <div class=cs::select::parts::ITEM>
                        {tick} {move || told(text.clone(), about.clone(), lit.get())}
                    </div>
                </div>
                <div class=cs::selectable_item::MEASURE_STRUT></div>
            </div>
        }
    };
    let entries = move || offer.entries.get().into_iter().enumerate();
    view! {
        <div
            class=cs::options_list::OPTIONS_LIST
            role="listbox"
            id=id.get_value()
            aria-multiselectable=offer.several.then_some("true")
        >
            {move || entries().map(entry).collect_view()}
        </div>
    }
    .into_any()
}

/// The button that opens a list, and the list. When nothing is chosen, the button `asks`.
fn opener(
    offer: Offer,
    says: Signal<String>,
    asks: Signal<bool>,
    label: Option<String>,
    off: Signal<bool>,
) -> AnyView {
    let popup = offer.popup;
    let list_id = StoredValue::new(fresh());
    let class = move || {
        classes([
            cs::button_trigger::BUTTON_TRIGGER,
            cs::button_trigger::HAS_CARET,
            when(popup.open.get(), cs::button_trigger::PRESSED),
            when(off.get(), cs::button_trigger::DISABLED),
        ])
    };
    let text = move || {
        classes([
            when(asks.get(), cs::select::parts::PLACEHOLDER),
            cs::select::parts::TRIGGER,
        ])
    };
    let chosen = move || {
        let entries = offer.entries.get_untracked();
        let is_chosen = |(value, ..): &Entry| offer.has.run(value.clone());
        entries.iter().position(is_chosen)
    };
    let here = move || {
        let here = popup.here.get().filter(|_| popup.open.get());
        here.map(|here| format!("{}-{here}", list_id.get_value()))
    };
    let (id, about) = named();
    view! {
        <div class=cs::dropdown::ROOT>
            <button
                type="button"
                class=class
                id=id
                role="combobox"
                aria-haspopup="listbox"
                aria-label=label
                aria-describedby=about
                aria-expanded=move || if popup.open.get() { "true" } else { "false" }
                aria-controls=list_id.get_value()
                aria-activedescendant=here
                disabled=off
                node_ref=popup.button
                on:click=move |_| {
                    if popup.open.get_untracked() {
                        popup.close();
                    } else {
                        popup.by_key.set(false);
                        popup.show(chosen());
                    }
                }
                on:keydown=move |event| {
                    let texts = offer.entries.get_untracked();
                    let texts: Vec<_> = texts.into_iter().map(|(_, text, _)| text).collect();
                    popup.key(&event, &texts, chosen(), |place| offer.take.run(place));
                }
                on:blur=move |_| popup.close()
            >
                <span class=text>{says}</span>
                <span class=cs::button_trigger::ARROW>
                    <Icon of=svg::CARET_DOWN_FILLED />
                </span>
            </button>
            {popup.view(move || list(offer, list_id))}
        </div>
    }
    .into_any()
}

/// One of many: values and their texts.
#[component]
pub fn Choice(
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    #[prop(into)] chosen: Signal<String>,
    #[prop(into)] choose: Callback<String>,
    #[prop(optional, into)] label: Option<String>,
    /// Shown until something is chosen.
    #[prop(optional, into)]
    empty: Option<Signal<String>>,
    #[prop(optional, into)] off: Signal<bool>,
) -> impl IntoView {
    let popup = Popup::new();
    let take = move |place: usize| {
        let value = options.with_untracked(|options| options.get(place).map(|it| it.0.clone()));
        if let Some(value) = value {
            popup.close();
            choose.run(value);
        }
    };
    let text = Memo::new(move |_| {
        let chosen = chosen.get();
        options.with(|options| {
            let found = options.iter().find(|(value, _)| *value == chosen);
            found.map(|(_, text)| text.clone())
        })
    });
    let says = move || {
        text.get()
            .or_else(|| empty.map(|empty| empty.get()))
            .unwrap_or_else(|| chosen.get())
    };
    let entries = move || {
        let entry = |(value, text)| (value, text, String::new());
        options.get().into_iter().map(entry).collect()
    };
    let offer = Offer {
        popup,
        entries: Signal::derive(entries),
        has: Callback::new(move |value: String| chosen.with(|chosen| *chosen == value)),
        take: Callback::new(take),
        several: false,
    };
    let asks = Signal::derive(move || text.with(Option::is_none));
    view! {
        <div class=cs::select::ROOT>
            {opener(offer, Signal::derive(says), asks, label, off)}
        </div>
    }
}

/// Any number of many: values, their texts and what is said below them.
#[component]
pub fn Several(
    #[prop(into)] options: Signal<Vec<(String, String, String)>>,
    chosen: RwSignal<Vec<String>>,
    /// What the button says.
    #[prop(into)]
    empty: Signal<String>,
    #[prop(optional, into)] label: Option<String>,
    #[prop(optional, into)] off: Signal<bool>,
) -> impl IntoView {
    let popup = Popup::new();
    let take = move |place: usize| {
        let value = options.with_untracked(|options| options.get(place).map(|it| it.0.clone()));
        let Some(value) = value else { return };
        chosen.update(|chosen| {
            let before = chosen.len();
            chosen.retain(|other| *other != value);
            if chosen.len() == before {
                chosen.push(value);
            }
        });
    };
    let offer = Offer {
        popup,
        entries: options,
        has: Callback::new(move |value: String| chosen.with(|chosen| chosen.contains(&value))),
        take: Callback::new(take),
        several: true,
    };
    let tokens = move || {
        let chosen = chosen.get();
        let options = options.get();
        let entry = |value: String| {
            let found = options.iter().find(|(other, ..)| *other == value);
            found
                .cloned()
                .unwrap_or((value.clone(), value, String::new()))
        };
        chosen.into_iter().map(entry).collect::<Vec<_>>()
    };
    let drop = move |value: String| chosen.update(|chosen| chosen.retain(|it| *it != value));
    view! {
        <div class=cs::multiselect::ROOT>
            {opener(offer, empty, Signal::stored(true), label, off)}
            <Tokens items=Signal::derive(tokens) drop=drop off=off />
        </div>
    }
}

/// What has been chosen, each with a button that takes it back.
#[component]
pub fn Tokens(
    /// Values, their texts and what is said below them.
    #[prop(into)]
    items: Signal<Vec<(String, String, String)>>,
    #[prop(into)] drop: Callback<String>,
    #[prop(optional, into)] off: Signal<bool>,
) -> impl IntoView {
    let t = use_t();
    let token = move |(value, text, about): Entry| {
        let name = t.fill("parts.take_back", [("name", text.clone())]);
        let text = told(text, about, false);
        view! {
            <li class=cs::token_list::LIST_ITEM>
                <div class=classes([cs::token::ROOT, cs::token::TOKEN_NORMAL])>
                    <div class=cs::token::TOKEN_BOX>
                        {text}
                        <button
                            type="button"
                            class=cs::token::DISMISS_BUTTON
                            aria-label=name
                            disabled=off
                            on:click=move |_| drop.run(value.clone())
                        >
                            <Icon of=svg::CLOSE />
                        </button>
                    </div>
                </div>
            </li>
        }
    };
    move || {
        let items = items.get();
        (!items.is_empty()).then(|| {
            let root = classes([
                cs::multiselect::TOKENS,
                cs::token_group::ROOT,
                cs::token_group::HAS_ITEMS,
                cs::token_group::NO_PADDING,
            ]);
            let list = classes([cs::token_list::LIST, cs::token_list::HORIZONTAL]);
            view! {
                <div class=root>
                    <div class=classes([cs::token_list::ROOT, cs::token_list::VERTICAL])>
                        <ul class=list>{items.into_iter().map(token).collect_view()}</ul>
                    </div>
                </div>
            }
        })
    }
}
