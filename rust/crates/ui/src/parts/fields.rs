//! What is filled in, ticked or switched.

use std::cell::Cell;

use leptos::context::Provider;
use leptos::prelude::*;

use super::{Choice, Icon, Size, classes};
use crate::cloudscape as cs;
use crate::cloudscape::svg;

thread_local! {
    static LAST: Cell<u32> = const { Cell::new(0) };
}

/// An identifier that no other element of the page has.
pub(super) fn fresh() -> String {
    LAST.with(|last| {
        last.set(last.get() + 1);
        format!("part-{}", last.get())
    })
}

/// The identifier that the name of a field and what is filled in have in common.
#[derive(Clone)]
struct Named(String);

/// The attributes `id` and `aria-describedby` of what stands in a field.
pub(crate) fn named() -> (Option<String>, Option<String>) {
    let id = use_context::<Named>().map(|Named(id)| id);
    let about = id
        .as_ref()
        .map(|id| format!("{id}-about {id}-wrong {id}-note"));
    (id, about)
}

fn when(so: bool, class: &'static str) -> &'static str {
    if so { class } else { "" }
}

/// Something to fill in, with its name, what it is for and what is wrong with it.
#[component]
pub fn Field(
    #[prop(into)] label: Signal<String>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    #[prop(optional, into)] note: Option<Signal<String>>,
    #[prop(optional, into)] wrong: Signal<Option<String>>,
    /// It has several parts to press or to fill in.
    #[prop(optional)]
    group: bool,
    children: Children,
) -> impl IntoView {
    let id = fresh();
    let part = |name: &str| format!("{id}-{name}");
    let (of_name, of_about, of_wrong, of_note) =
        (part("name"), part("about"), part("wrong"), part("note"));
    let name = if group {
        view! { <span class=cs::form_field::LABEL id=of_name.clone()>{label}</span> }.into_any()
    } else {
        view! { <label class=cs::form_field::LABEL for=id.clone()>{label}</label> }.into_any()
    };
    let inside = if group {
        children().into_any()
    } else {
        view! { <Provider value=Named(id)>{children()}</Provider> }.into_any()
    };
    let is_wrong = Memo::new(move |_| wrong.with(Option::is_some));
    let says = move || {
        wrong.get().map(|wrong| {
            view! {
                <div class=cs::form_field::ERROR id=of_wrong.clone()>
                    <div class=cs::form_field::ERROR_ICON_SHAKE_WRAPPER>
                        <div class=cs::form_field::ERROR_ICON_SCALE_WRAPPER>
                            <Icon of=svg::STATUS_NEGATIVE size=Size::Small />
                        </div>
                    </div>
                    <span class=cs::form_field::ERROR__MESSAGE>{wrong}</span>
                </div>
            }
        })
    };
    let has_note = Memo::new(move |_| note.is_some_and(|note| !note.with(String::is_empty)));
    let hints = move || when(is_wrong.get() || has_note.get(), cs::form_field::HINTS);
    let below = move || {
        let below = when(
            is_wrong.get(),
            cs::form_field::CONSTRAINT_HAS_VALIDATION_TEXT,
        );
        classes([cs::form_field::CONSTRAINT, below])
    };
    view! {
        <div
            class=cs::form_field::ROOT
            role=group.then_some("group")
            aria-labelledby=group.then_some(of_name)
        >
            <div class=cs::form_field::LABEL_WRAPPER>{name}</div>
            {about
                .map(|about| {
                    view! { <div class=cs::form_field::DESCRIPTION id=of_about>{about}</div> }
                })}
            <div class=cs::form_field::CONTROLS>
                <div class=cs::form_field::CONTROL>{inside}</div>
            </div>
            <div class=hints aria-live="polite">
                {says}
                {note.map(|note| view! { <div class=below id=of_note>{note}</div> })}
            </div>
        </div>
    }
}

/// One line to fill in.
#[component]
pub fn Line(
    text: RwSignal<String>,
    /// What it is for, where no text beside it says so.
    #[prop(optional, into)]
    label: Option<String>,
    #[prop(optional, into)] example: Option<Signal<String>>,
    /// `text`, `search`, `number`, `password`, `url` or `datetime-local`.
    #[prop(default = "text")]
    kind: &'static str,
    #[prop(optional, into)] off: Signal<bool>,
    /// What is in it cannot be used.
    #[prop(optional, into)]
    wrong: Signal<bool>,
    /// It can be read and copied only.
    #[prop(optional)]
    fixed: bool,
    #[prop(optional, into)] change: Option<Callback<String>>,
) -> impl IntoView {
    let searches = kind == "search";
    let around = move || {
        classes([
            cs::input::INPUT_FIELD,
            when(wrong.get(), cs::input::INPUT_FIELD_INVALID),
            when(off.get(), cs::input::INPUT_FIELD_DISABLED),
        ])
    };
    let class = move || {
        classes([
            cs::input::INPUT,
            when(wrong.get(), cs::input::INPUT_INVALID),
            when(fixed, cs::input::INPUT_READONLY),
            when(searches, cs::input::INPUT_TYPE_SEARCH),
            when(searches, cs::input::INPUT_HAS_ICON_START),
        ])
    };
    let icon = searches.then(|| {
        view! {
            <span class=cs::input::INPUT_ICON_START>
                <Icon of=svg::SEARCH />
            </span>
        }
    });
    let (id, about) = named();
    view! {
        <div class=cs::input::INPUT_CONTAINER>
            {icon} <div class=around>
                <input
                    class=class
                    id=id
                    type=kind
                    aria-label=label
                    aria-describedby=about
                    placeholder=example
                    autocomplete="off"
                    spellcheck="false"
                    readonly=fixed
                    prop:value=text
                    disabled=off
                    aria-invalid=move || wrong.get().then_some("true")
                    on:input=move |event| {
                        let typed = event_target_value(&event);
                        text.set(typed.clone());
                        if let Some(change) = change {
                            change.run(typed);
                        }
                    }
                />
            </div>
        </div>
    }
}

/// Several lines to fill in.
#[component]
pub fn Area(
    text: RwSignal<String>,
    #[prop(optional, into)] label: Option<String>,
    #[prop(optional, into)] example: Option<Signal<String>>,
    #[prop(default = 3)] rows: u32,
    /// Every letter is as wide as the others, and long lines go on.
    #[prop(optional)]
    code: bool,
    /// How many letters fit at most.
    #[prop(optional)]
    longest: Option<u32>,
    #[prop(optional, into)] off: Signal<bool>,
    #[prop(optional, into)] wrong: Signal<bool>,
    #[prop(optional, into)] change: Option<Callback<String>>,
) -> impl IntoView {
    let class = move || {
        classes([
            cs::textarea::TEXTAREA,
            cs::textarea::TEXTAREA_RESIZE_BOTH,
            when(wrong.get(), cs::textarea::TEXTAREA_INVALID),
            when(code, "code"),
        ])
    };
    let (id, about) = named();
    view! {
        <span class="area">
            <textarea
                class=class
                id=id
                rows=rows
                aria-label=label
                aria-describedby=about
                placeholder=example
                autocomplete="off"
                spellcheck=code.then_some("false")
                maxlength=longest
                prop:value=text
                disabled=off
                aria-invalid=move || wrong.get().then_some("true")
                on:input=move |event| {
                    let typed = event_target_value(&event);
                    text.set(typed.clone());
                    if let Some(change) = change {
                        change.run(typed);
                    }
                }
            ></textarea>
        </span>
    }
}

/// Tells what somebody wants, and shows what is so until that has changed.
fn switched(event: &leptos::ev::Event, on: Signal<bool>, change: Callback<bool>) {
    let input = event_target::<web_sys::HtmlInputElement>(event);
    change.run(input.checked());
    if let Some(on) = on.try_get_untracked() {
        input.set_checked(on);
    }
}

/// What is to be pressed, its text and what is said below that.
struct Switch {
    /// The looks of the whole and of what is pressed.
    class: String,
    control: Signal<String>,
    outline: &'static str,
    drawing: AnyView,
    input: AnyView,
    text: AnyView,
    about: Option<AnyView>,
    off: Signal<bool>,
}

fn switch(it: Switch) -> AnyView {
    let off = it.off;
    let control = it.control;
    let control = move || classes([cs::abstract_switch::CONTROL, &control.get()]);
    let label = move || {
        let off = when(off.get(), cs::abstract_switch::LABEL_DISABLED);
        classes([cs::abstract_switch::LABEL, off])
    };
    let about = it.about.map(|about| {
        let class = move || {
            let off = when(off.get(), cs::abstract_switch::DESCRIPTION_DISABLED);
            classes([
                cs::abstract_switch::DESCRIPTION,
                cs::abstract_switch::DESCRIPTION_BOTTOM_PADDING,
                off,
            ])
        };
        view! { <span class=class>{about}</span> }
    });
    view! {
        <label class=classes([cs::abstract_switch::WRAPPER, &it.class])>
            <span class=cs::abstract_switch::LABEL_WRAPPER>
                <span class=control>
                    {it.drawing} {it.input}
                    <span class=classes([cs::abstract_switch::OUTLINE, it.outline])></span>
                </span>
                <span class=cs::abstract_switch::CONTENT>
                    <span class=label>{it.text}</span>
                    {about}
                </span>
            </span>
        </label>
    }
    .into_any()
}

/// The drawing of a box, with a tick when it is on.
pub(super) fn tick(on: Signal<bool>, off: Signal<bool>) -> AnyView {
    let of_box = move || {
        classes([
            cs::checkbox_icon::STYLED_BOX,
            when(on.get(), cs::checkbox_icon::STYLED_BOX_CHECKED),
            when(off.get(), cs::checkbox_icon::STYLED_BOX_DISABLED),
        ])
    };
    let of_line = move || {
        classes([
            cs::checkbox_icon::STYLED_LINE,
            when(off.get(), cs::checkbox_icon::STYLED_LINE_DISABLED),
        ])
    };
    let line = move || {
        on.get()
            .then(|| view! { <polyline class=of_line points="3.5,8 7,11 12,4"></polyline> })
    };
    view! {
        <svg
            class=cs::checkbox_icon::ROOT
            viewBox="0 0 16 16"
            aria-hidden="true"
            focusable="false"
        >
            <rect class=of_box x="0.5" y="0.5" rx="3" ry="3" width="15" height="15"></rect>
            {line}
        </svg>
    }
    .into_any()
}

/// A box to tick.
#[component]
pub fn Check(
    #[prop(into)] on: Signal<bool>,
    #[prop(into)] change: Callback<bool>,
    #[prop(optional, into)] off_limits: Signal<bool>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    children: Children,
) -> impl IntoView {
    let input = view! {
        <input
            class=cs::abstract_switch::NATIVE_INPUT
            type="checkbox"
            checked=on
            prop:checked=on
            disabled=off_limits
            on:change=move |event| switched(&event, on, change)
        />
    };
    switch(Switch {
        class: cs::checkbox::ROOT.into(),
        control: Signal::stored(cs::checkbox::CHECKBOX_CONTROL.into()),
        outline: cs::checkbox::OUTLINE,
        drawing: tick(on, off_limits),
        input: input.into_any(),
        text: children().into_any(),
        about: about.map(IntoAny::into_any),
        off: off_limits,
    })
}

/// On or off.
#[component]
pub fn Toggle(
    #[prop(into)] on: Signal<bool>,
    #[prop(into)] change: Callback<bool>,
    #[prop(optional, into)] off_limits: Signal<bool>,
    children: Children,
) -> impl IntoView {
    let control = move || {
        let (on, off) = (on.get(), off_limits.get());
        classes([
            cs::toggle::TOGGLE_CONTROL,
            when(on, cs::toggle::TOGGLE_CONTROL_CHECKED),
            when(off, cs::toggle::TOGGLE_CONTROL_DISABLED),
        ])
    };
    let handle = move || {
        let (on, off) = (on.get(), off_limits.get());
        classes([
            cs::toggle::TOGGLE_HANDLE,
            when(on, cs::toggle::TOGGLE_HANDLE_CHECKED),
            when(off, cs::toggle::TOGGLE_HANDLE_DISABLED),
        ])
    };
    let input = view! {
        <input
            class=cs::abstract_switch::NATIVE_INPUT
            type="checkbox"
            role="switch"
            checked=on
            prop:checked=on
            disabled=off_limits
            on:change=move |event| switched(&event, on, change)
        />
    };
    switch(Switch {
        class: cs::toggle::ROOT.into(),
        control: Signal::derive(control),
        outline: cs::toggle::OUTLINE,
        drawing: view! { <span class=handle></span> }.into_any(),
        input: input.into_any(),
        text: children().into_any(),
        about: None,
        off: off_limits,
    })
}

/// One of a few choices, each with a sentence about it: `options` are value, text and sentence.
#[component]
pub fn Radios(
    /// Tells the choices of this question from those of others on the page.
    name: &'static str,
    #[prop(into)] options: Signal<Vec<(String, String, String)>>,
    #[prop(into)] chosen: Signal<String>,
    #[prop(into)] choose: Callback<String>,
    #[prop(optional, into)] off: Signal<bool>,
    /// They stand beside each other in frames.
    #[prop(optional)]
    tiles: bool,
) -> impl IntoView {
    let option = move |(value, text, about): (String, String, String)| {
        let mine = value.clone();
        let on = Memo::new(move |_| chosen.with(|chosen| *chosen == mine));
        let of_off = move || when(off.get(), cs::radio_button::STYLED_CIRCLE_DISABLED);
        let border = move || classes([cs::radio_button::STYLED_CIRCLE_BORDER, of_off()]);
        let fill = move || {
            let checked = when(on.get(), cs::radio_button::STYLED_CIRCLE_CHECKED);
            classes([cs::radio_button::STYLED_CIRCLE_FILL, of_off(), checked])
        };
        let drawing = view! {
            <svg viewBox="0 0 100 100" focusable="false" aria-hidden="true">
                <circle class=border stroke-width="6.25" cx="50" cy="50" r="46"></circle>
                <circle class=fill stroke-width="30" cx="50" cy="50" r="35"></circle>
            </svg>
        };
        let input = view! {
            <input
                class=cs::abstract_switch::NATIVE_INPUT
                type="radio"
                name=name
                checked=on
                prop:checked=on
                disabled=off
                on:change=move |_| choose.run(value.clone())
            />
        };
        let told = !about.is_empty();
        let class = match (tiles, told) {
            (true, _) => String::new(),
            (_, true) => classes([
                cs::radio_group::RADIO,
                cs::radio_group::RADIO__HAS_DESCRIPTION,
            ]),
            _ => cs::radio_group::RADIO.into(),
        };
        let one = switch(Switch {
            class,
            control: Signal::stored(cs::radio_button::RADIO_CONTROL.into()),
            outline: cs::radio_button::OUTLINE,
            drawing: drawing.into_any(),
            input: input.into_any(),
            text: text.into_any(),
            about: told.then(|| about.into_any()),
            off,
        });
        if !tiles {
            return one;
        }
        let tile = move || {
            classes([
                cs::tiles::TILE_CONTAINER,
                cs::tiles::REFRESH,
                when(told, cs::tiles::HAS_METADATA),
                when(on.get(), cs::tiles::SELECTED),
                when(off.get(), cs::tiles::DISABLED),
            ])
        };
        view! {
            <div class=tile>
                <div class=classes([cs::tiles::CONTROL, cs::tiles::NO_IMAGE])>{one}</div>
            </div>
        }
        .into_any()
    };
    let (class, inside) = if tiles {
        let columns = classes([cs::tiles::COLUMNS, "beside"]);
        (cs::tiles::ROOT, columns)
    } else {
        (cs::radio_group::RADIO_GROUP, "plain".into())
    };
    view! {
        <div class=class role="radiogroup">
            <div class=inside>
                {move || options.get().into_iter().map(option).collect_view()}
            </div>
        </div>
    }
}

/// One of a few.
#[component]
pub fn Segments<V: Clone + PartialEq + Send + Sync + 'static>(
    #[prop(into)] label: Signal<String>,
    /// What can be chosen, with its text.
    choices: Vec<(V, String)>,
    #[prop(into)] chosen: Signal<V>,
    #[prop(into)] choose: Callback<V>,
) -> impl IntoView {
    let choice = move |(value, text): (V, String)| {
        let mine = value.clone();
        let is_chosen = Memo::new(move |_| chosen.get() == mine);
        let class = move || {
            classes([
                cs::segmented_control::SEGMENT,
                when(is_chosen.get(), cs::segmented_control::SELECTED),
                cs::segmented_control::REFRESH,
            ])
        };
        view! {
            <button
                type="button"
                class=class
                aria-pressed=move || if is_chosen.get() { "true" } else { "false" }
                on:click=move |_| choose.run(value.clone())
            >
                <span>{text}</span>
            </button>
        }
    };
    // Where they do not fit beside each other, the same choices open below one button.
    let names = choices.iter().enumerate();
    let names: Vec<_> = names
        .map(|(index, (_, text))| (index.to_string(), text.clone()))
        .collect();
    let values = StoredValue::new(choices.iter().map(|(value, _)| value.clone()).collect());
    let place = move || {
        let chosen = chosen.get();
        let place = values.with_value(|values: &Vec<V>| values.iter().position(|it| *it == chosen));
        place.map(|place| place.to_string()).unwrap_or_default()
    };
    let choose_place = move |place: String| {
        let place = place.parse::<usize>().ok();
        let value = values.with_value(|values| place.and_then(|place| values.get(place).cloned()));
        if let Some(value) = value {
            choose.run(value);
        }
    };
    let row = classes([
        cs::segmented_control::SEGMENT_PART,
        match choices.len() {
            2 => cs::segmented_control::SEGMENT_COUNT_2,
            3 => cs::segmented_control::SEGMENT_COUNT_3,
            4 => cs::segmented_control::SEGMENT_COUNT_4,
            _ => "",
        },
        cs::segmented_control::REFRESH,
    ]);
    view! {
        <div class=cs::segmented_control::ROOT>
            <div class=row role="group" aria-label=label>
                {choices.into_iter().map(choice).collect_view()}
            </div>
            <div class=cs::segmented_control::SELECT>
                <div class=cs::form_field::LABEL_WRAPPER aria-hidden="true">
                    <span class=cs::form_field::LABEL>{label}</span>
                </div>
                <Choice
                    options=Signal::stored(names)
                    chosen=Signal::derive(place)
                    choose=choose_place
                    label=label.get_untracked()
                />
            </div>
        </div>
    }
}
