//! The frame around every screen: the bar at the top and the menu at the side.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::brand::AppIcon;
use crate::browser::{on_resize, window};
use crate::cloudscape as cs;
use crate::cloudscape::svg;
use crate::i18n::{Locale, use_t};
use crate::parts::{Badge, Button, Icon, Kind, Menu, Tone, classes};
use crate::router::{Link, use_router};

/// A place the menu leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: &'static str,
    pub name: &'static str,
    /// How much is waiting there.
    pub waiting: usize,
    /// It is on another host, which has no part in the address of this page.
    pub origin: Option<String>,
    /// What is shown belongs to it, whatever its address.
    pub here: bool,
}

fn current_path(path: &str, sections: &[Section]) -> Option<&'static str> {
    let places = || sections.iter().flat_map(|(_, links)| links);
    if let Some(here) = places().find(|place| place.here) {
        return Some(here.path);
    }
    places()
        .filter(|place| place.origin.is_none())
        .map(|place| place.path)
        .filter(|link| {
            path == *link
                || path
                    .strip_prefix(link)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|link| link.len())
}

impl Place {
    pub fn new(path: &'static str, name: &'static str) -> Self {
        Self {
            path,
            name,
            waiting: 0,
            origin: None,
            here: false,
        }
    }
}

/// The key of a heading and what is below it.
pub type Section = (&'static str, Vec<Place>);

/// Something to press in the bar at the top.
#[component]
pub fn Tool(
    /// One of `svg`.
    #[prop(optional, into)]
    icon: Option<Signal<&'static str>>,
    #[prop(into)] text: Signal<String>,
    #[prop(optional, into)] busy: Signal<bool>,
    /// It leads to another page.
    #[prop(optional)]
    leads: bool,
    #[prop(into)] press: Callback<()>,
) -> impl IntoView {
    let place = classes([
        cs::top_navigation::UTILITY_WRAPPER,
        cs::top_navigation::UTILITY_TYPE_BUTTON_LINK,
    ]);
    let class = classes([
        cs::link::LINK,
        cs::link::VARIANT_TOP_NAVIGATION,
        cs::link::FONT_SIZE_BODY_M,
        "bare",
    ]);
    let of_text = match icon {
        Some(_) => cs::top_navigation::UTILITY_LINK_ICON,
        None => "",
    };
    view! {
        <div class=place>
            <button
                type="button"
                class=class
                title=text
                data-leads=leads.then_some("")
                // Disabled, it would lose the focus.
                aria-disabled=move || busy.get().then_some("true")
                aria-busy=move || busy.get().then_some("true")
                on:click=move |_| {
                    if !busy.get_untracked() {
                        press.run(());
                    }
                }
            >
                {icon.map(|icon| move || view! { <Icon of=icon.get() /> })}
                <span class=of_text>{text}</span>
            </button>
        </div>
    }
}

/// The languages in a row, for a page without the frame.
#[component]
pub fn Languages() -> impl IntoView {
    let t = use_t();
    let choice = move |locale: Locale| {
        view! {
            <button
                type="button"
                class:on=move || t.locale() == locale
                aria-pressed=move || if t.locale() == locale { "true" } else { "false" }
                lang=locale.code()
                title=locale.name()
                on:click=move |_| t.speak(locale)
            >
                {locale.code().to_uppercase()}
            </button>
        }
    };
    view! {
        <div class="lang" role="group" aria-label=t.at("parts.language")>
            {Locale::ALL.map(choice).collect_view()}
        </div>
    }
}

/// The languages in the bar at the top.
#[component]
pub fn LanguageMenu() -> impl IntoView {
    let t = use_t();
    let item = move |locale: Locale| {
        let speak = Callback::new(move |()| t.speak(locale));
        (locale.name().to_owned(), speak)
    };
    let items = Locale::ALL.map(item).to_vec();
    view! {
        <Menu
            icon=svg::GLOBE
            text=Signal::derive(move || t.locale().name().to_owned())
            label=t.at("parts.languages")
            items=Signal::stored(items)
        />
    }
}

/// An entry of the menu at the side.
fn entry(inside: AnyView) -> AnyView {
    view! {
        <span class=cs::side_navigation::LINK_TEXT_WRAPPER>
            <span class=cs::side_navigation::LINK_TEXT_WRAPPER_CONTENT>{inside}</span>
        </span>
    }
    .into_any()
}

/// A part of the menu at the side, under its heading.
fn listed(name: AnyView, entries: Vec<AnyView>) -> AnyView {
    let list = classes([
        cs::side_navigation::LIST,
        cs::side_navigation::LIST_VARIANT_SECTION,
    ]);
    let entry = |entry| view! { <li class=cs::side_navigation::LIST_ITEM>{entry}</li> };
    let entries = entries.into_iter().map(entry).collect_view();
    view! {
        <li class=cs::side_navigation::LIST_ITEM>
            <h3 class="menu-part">{name}</h3>
            <ul class=list>{entries}</ul>
        </li>
    }
    .into_any()
}

/// `tools` stand in the bar at the top, `places` in the menu at the side.
#[component]
pub fn Shell(
    #[prop(into)] title: Signal<String>,
    #[prop(into)] places: Signal<Vec<Section>>,
    #[prop(optional, into)] tools: ViewFn,
    #[prop(optional, into)] location: ViewFn,
    children: Children,
) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    // The menu at the side is there until somebody closes it.
    let closed = RwSignal::new(false);
    let tools_open = RwSignal::new(false);
    Effect::new(move || {
        router.path();
        tools_open.set(false);
    });
    // On a phone they lie over the page, so a press beside them puts them away.
    let bar = NodeRef::<html::Header>::new();
    let opener = NodeRef::<html::Button>::new();
    Effect::new(move || {
        let pressed = window_event_listener(leptos::ev::pointerdown, move |event| {
            let target = event.target().and_then(|target| target.dyn_into().ok());
            let header = bar.try_get_untracked().flatten();
            if header.is_some_and(|header| !header.contains(target.as_ref())) {
                let _ = tools_open.try_set(false);
            }
        });
        on_cleanup(move || pressed.remove());
    });
    let put_away = move || {
        if tools_open.get_untracked() {
            tools_open.set(false);
            if let Some(opener) = opener.get_untracked() {
                let _ = opener.focus();
            }
        }
    };
    // What one of their menus does can be seen only behind them.
    let chosen = move |event: leptos::ev::MouseEvent| {
        let target = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok());
        let entry = target.and_then(|target| {
            target
                .closest("[role='menuitem'], [data-leads]")
                .ok()
                .flatten()
        });
        if entry.is_some() {
            put_away();
        }
    };
    let left = move |event: leptos::ev::KeyboardEvent| {
        if event.key() == "Escape" && !event.default_prevented() {
            put_away();
        }
    };
    // Whoever came by the keyboard goes on inside of the new page and not before the menu again.
    let page = NodeRef::<html::Main>::new();
    Effect::new(move |was: Option<String>| {
        let path = router.path();
        if was.is_some_and(|was| was != path)
            && let Some(page) = page.get_untracked()
        {
            // The router goes to the top, where the menu of a phone is.
            let options = web_sys::FocusOptions::new();
            options.set_prevent_scroll(true);
            let _ = page.focus_with_options(&options);
        }
        path
    });
    // Where the words of the tools leave too little of the title, the icons of some are enough,
    // and of all where it is still less than half.
    Effect::new(move || {
        let Some(bar) = bar.get() else { return };
        if window().is_some() {
            let header = bar.clone();
            on_resize(&bar, move || {
                let classes = header.class_list();
                let _ = classes.remove_2("snug", "tight");
                let title = header.query_selector("a > span").ok().flatten();
                let Some(title) = title else { return };
                if title.scroll_width() > title.client_width() {
                    let _ = classes.add_1("snug");
                }
                if title.scroll_width() > 2 * title.client_width() {
                    let _ = classes.add_1("tight");
                }
            });
        }
    });
    let class = move || {
        let menu = if closed.get() { "closed" } else { "" };
        let tools = if tools_open.get() { "tools-open" } else { "" };
        // A page before the sign-in has nowhere else to go.
        let only = if places.with(Vec::is_empty) {
            "only"
        } else {
            ""
        };
        classes(["shell", menu, tools, only])
    };
    let current =
        Memo::new(move |_| places.with(|sections| current_path(&router.path(), sections)));
    let place = move |place: Place| {
        let here = Memo::new(move |_| current.get() == Some(place.path));
        let waiting = (place.waiting > 0).then(|| {
            let count = match place.waiting {
                ..100 => place.waiting.to_string(),
                _ => "99+".into(),
            };
            view! {
                <span class=cs::side_navigation::INFO>
                    <Badge tone=Tone::Bad>{count}</Badge>
                </span>
            }
        });
        let class = move || {
            let active = match here.get() {
                true => cs::side_navigation::LINK_ACTIVE,
                false => "",
            };
            classes([cs::side_navigation::LINK, active])
        };
        if let Some(origin) = place.origin {
            let href = format!("{origin}{}", place.path);
            return view! {
                <a href=href class=class aria-current=move || here.get().then_some("page")>
                    {entry(t.text(place.name).into_any())}
                </a>
            }
            .into_any();
        }
        let link = view! {
            <Link
                to=place.path
                class=Signal::derive(class)
                current=here
            >
                {entry(t.text(place.name).into_any())}
            </Link>
        };
        match waiting {
            Some(waiting) => view! {
                <div class=cs::side_navigation::LIST_ITEM__LINK_WITH_INFO>{link} {waiting}</div>
            }
            .into_any(),
            None => link.into_any(),
        }
    };
    let part = move |(name, places): Section| {
        let entries: Vec<_> = places.into_iter().map(place).collect();
        if name.is_empty() {
            entries
                .into_iter()
                .map(|item| view! { <li class=cs::side_navigation::LIST_ITEM>{item}</li> })
                .collect_view()
                .into_any()
        } else {
            listed(t.text(name).into_any(), entries)
        }
    };
    let reopener = move || {
        view! {
            <button
                type="button"
                class="opener reopener"
                aria-label=t.at("parts.menu")
                aria-expanded="false"
                on:click=move |_| closed.set(false)
            >
                <Icon of=svg::MENU />
            </button>
        }
    };
    let list = classes([
        cs::side_navigation::LIST,
        cs::side_navigation::LIST_VARIANT_ROOT,
        cs::side_navigation::LIST_VARIANT_ROOT__FIRST,
    ]);
    let line = classes([
        cs::side_navigation::DIVIDER,
        cs::side_navigation::DIVIDER_HEADER,
    ]);
    view! {
        <div class=class>
            <div class="awsui-context-top-navigation bar">
                <header
                    class=cs::top_navigation::TOP_NAVIGATION
                    node_ref=bar
                    on:keydown=left
                >
                    <div class=cs::top_navigation::PADDING_BOX>
                        <div class=cs::top_navigation::IDENTITY>
                            <Link to="/" class=cs::top_navigation::IDENTITY_LINK>
                                <AppIcon class=cs::top_navigation::LOGO />
                                <span class=cs::top_navigation::TITLE>{title}</span>
                            </Link>
                        </div>
                        {location.run()}
                        <button
                            type="button"
                            class="bare tools-opener"
                            node_ref=opener
                            aria-label=t.at("parts.more")
                            aria-expanded=move || if tools_open.get() { "true" } else { "false" }
                            on:click=move |_| tools_open.update(|open| *open = !*open)
                        >
                            <Icon of=svg::ELLIPSIS />
                        </button>
                        <div
                            class=classes([cs::top_navigation::UTILITIES, "tools"])
                            on:click=chosen
                        >
                            {tools.run()}
                        </div>
                    </div>
                </header>
            </div>
            // On a phone every place is there to be seen, in as many rows as they need.
            <div class="phone-bar">
                {move || {
                    let sections = places.get();
                    (!sections.is_empty())
                        .then(|| {
                            view! {
                                <nav class="play-tabs" aria-label=t.at("parts.menu")>
                                    {sections
                                        .into_iter()
                                        .flat_map(|(_, links)| links)
                                        .map(place)
                                        .collect_view()}
                                </nav>
                            }
                        })
                }}
            </div>
            <div class="body">
                {reopener()} <nav class="side" aria-label=t.at("parts.menu")>
                    <div class="shut">
                        <Button
                            kind=Kind::Icon
                            icon=svg::ANGLE_LEFT
                            label=t.at("parts.close_menu")
                            press=move |()| closed.set(true)
                        />
                    </div>
                    <div class=cs::side_navigation::ROOT>
                        <h2 class=cs::side_navigation::HEADER>
                            <Link to="/" class=cs::side_navigation::HEADER_LINK>
                                {t.at("parts.menu")}
                            </Link>
                        </h2>
                        <hr class=line role="presentation" />
                        <div class=cs::side_navigation::LIST_CONTAINER>
                            <ul class=list>
                                {move || places.get().into_iter().map(part).collect_view()}
                            </ul>
                        </div>
                    </div>
                </nav>
                <main class="content stack" tabindex="-1" node_ref=page>{children()}</main>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_tracks_the_nearest_parent_on_a_path_boundary() {
        let sections = vec![(
            "",
            vec![
                Place::new("/events/new", "create"),
                Place::new("/events", "events"),
            ],
        )];
        assert_eq!(
            current_path("/events/e1/report", &sections),
            Some("/events")
        );
        assert_eq!(current_path("/events/new", &sections), Some("/events/new"));
        assert_eq!(current_path("/events-other", &sections), None);
    }

    #[test]
    fn a_page_of_another_host_can_still_say_where_it_belongs() {
        let elsewhere = |path, here| Place {
            origin: Some("http://127.0.0.1:1".into()),
            here,
            ..Place::new(path, "name")
        };
        let sections = vec![(
            "",
            vec![elsewhere("/play", true), elsewhere("/problems", false)],
        )];
        // The address of this page looks like another place of the other host.
        assert_eq!(current_path("/problems/job", &sections), Some("/play"));
        let sections = vec![("", vec![elsewhere("/problems", false)])];
        assert_eq!(current_path("/problems/job", &sections), None);
    }
}
