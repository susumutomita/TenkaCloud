//! A menu in the bar at the top.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::{Icon, classes};
use crate::browser;
use crate::cloudscape as cs;
use crate::cloudscape::svg;

/// A menu that opens below its button.
#[component]
pub fn Menu(
    /// One of `svg`.
    icon: &'static str,
    #[prop(into)] text: Signal<String>,
    /// What it is for, where its text does not say so.
    #[prop(optional, into)]
    label: Option<Signal<String>>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    /// Texts and what they do.
    #[prop(into)]
    items: Signal<Vec<(String, Callback<()>)>>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    // Towards the middle of the page.
    let leftwards = RwSignal::new(false);
    let whole = NodeRef::<html::Div>::new();
    let button = NodeRef::<html::Button>::new();
    // The focus also leaves when another screen takes the place of this one.
    let close = move || {
        let _ = open.try_set(false);
    };
    let focus = move |place: usize| {
        if let Some(whole) = whole.get_untracked() {
            browser::focus(&whole, &format!("[data-place='{place}']"));
        }
    };
    let toggle = move |_| {
        let window = browser::window().and_then(|window| window.inner_width().ok()?.as_f64());
        if let (Some(button), Some(width)) = (button.get_untracked(), window) {
            leftwards.set(button.get_bounding_client_rect().left() + 220.0 > width);
        }
        open.update(|open| *open = !*open);
    };
    // The first entry has the focus as soon as it is there.
    Effect::new(move || {
        if open.get() {
            focus(0);
        }
    });
    let leave = move |event: leptos::ev::FocusEvent| {
        let next = event.related_target();
        let next = next.and_then(|next| next.dyn_into::<web_sys::Node>().ok());
        if let Some(whole) = whole.try_get_untracked().flatten()
            && !whole.contains(next.as_ref())
        {
            close();
        }
    };
    let back = move || {
        close();
        if let Some(button) = button.get_untracked() {
            let _ = button.focus();
        }
    };
    let item = move |(place, (text, act)): (usize, (String, Callback<()>))| {
        let last = move || items.with_untracked(Vec::len).max(1) - 1;
        let take = move || {
            close();
            act.run(());
        };
        let key = move |event: leptos::ev::KeyboardEvent| {
            match &*event.key() {
                "Enter" | " " => take(),
                "Escape" => back(),
                "ArrowDown" => focus(if place == last() { 0 } else { place + 1 }),
                "ArrowUp" => focus(if place == 0 { last() } else { place - 1 }),
                "Home" => focus(0),
                "End" => focus(last()),
                _ => return,
            }
            event.prevent_default();
        };
        let class = classes([cs::button_dropdown::item_element::ITEM_ELEMENT, "entry"]);
        view! {
            <li class=class role="presentation">
                <span
                    class=cs::button_dropdown::item_element::MENU_ITEM
                    role="menuitem"
                    tabindex="-1"
                    data-place=place
                    on:click=move |_| take()
                    on:keydown=key
                    on:mousemove=move |_| focus(place)
                >
                    <div class=cs::button_dropdown::item_element::CONTENT_WRAPPER>
                        <div class=cs::button_dropdown::item_element::MAIN_ROW>
                            <div>{text}</div>
                        </div>
                    </div>
                </span>
            </li>
        }
    };
    let sheet = move || {
        let side = if leftwards.get() {
            cs::dropdown::DROPDOWN_DROP_LEFT
        } else {
            cs::dropdown::DROPDOWN_DROP_RIGHT
        };
        let class = classes([
            cs::dropdown::DROPDOWN,
            "awsui-context-top-navigation",
            cs::dropdown::OPEN,
            cs::dropdown::WITH_LIMITED_WIDTH,
            cs::dropdown::REFRESH,
            cs::dropdown::USE_FLEXIBLE_WIDTH,
            side,
        ]);
        let wrapper = classes([
            cs::dropdown::DROPDOWN_CONTENT_WRAPPER,
            cs::dropdown::REFRESH,
        ]);
        let list = classes([
            cs::options_list::OPTIONS_LIST,
            cs::options_list::DECREASE_BLOCK_MARGIN,
        ]);
        // Who has no number has no line for it either.
        let about = about.map(|about| {
            move || (!about.read().is_empty()).then(|| view! { <p class="about">{about}</p> })
        });
        view! {
            <div class=class style="min-inline-size: 100%" data-open="true" data-animating="true">
                <div class=wrapper>
                    <div class=cs::dropdown::DROPDOWN_CONTENT>
                        {about}
                        <ul class=list role="menu" aria-label=move || text.get()>
                            {move || items.get().into_iter().enumerate().map(item).collect_view()}
                        </ul>
                    </div>
                </div>
            </div>
        }
    };
    let class = move || {
        let expanded = if open.get() {
            cs::menu_dropdown::EXPANDED
        } else {
            ""
        };
        classes([cs::menu_dropdown::BUTTON, expanded])
    };
    let caret = move || {
        let class = if open.get() {
            cs::button_dropdown::ROTATE_OPEN
        } else {
            cs::button_dropdown::ROTATE
        };
        view! { <Icon of=svg::CARET_DOWN_FILLED class=class /> }
    };
    let place = classes([
        cs::top_navigation::UTILITY_WRAPPER,
        cs::top_navigation::UTILITY_TYPE_MENU_DROPDOWN,
    ]);
    let stretched = cs::dropdown::STRETCH_TRIGGER_HEIGHT;
    view! {
        <div class=place node_ref=whole on:focusout=leave>
            <div class=cs::button_dropdown::BUTTON_DROPDOWN>
                <div class=classes([cs::dropdown::ROOT, stretched])>
                    <div class=stretched>
                        <div class=cs::button_dropdown::DROPDOWN_TRIGGER>
                            <button
                                type="button"
                                class=class
                                aria-label=label
                                aria-haspopup="menu"
                                aria-expanded=move || if open.get() { "true" } else { "false" }
                                node_ref=button
                                on:click=toggle
                                on:keydown=move |event| {
                                    if event.key() == "ArrowDown" {
                                        event.prevent_default();
                                        open.set(true);
                                    }
                                }
                            >
                                <Icon of=icon class=cs::menu_dropdown::ICON />
                                <span class=cs::menu_dropdown::TEXT>{text}</span>
                                {caret}
                            </button>
                        </div>
                    </div>
                    {move || open.get().then(sheet)}
                </div>
            </div>
        </div>
    }
}
