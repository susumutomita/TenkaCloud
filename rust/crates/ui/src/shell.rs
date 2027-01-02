//! The frame around every screen: the bar at the top and the menu at the side.

use leptos::html;
use leptos::prelude::*;

use crate::brand::AppIcon;
use crate::browser::{on_resize, window};
use crate::cloudscape as cs;
use crate::cloudscape::svg;
use crate::i18n::{Locale, T, use_t};
use crate::parts::{Badge, Button, Icon, Kind, Menu, Tone, classes, section};
use crate::router::{Link, use_router};

/// A place the menu leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: &'static str,
    pub name: &'static str,
    /// How much is waiting there.
    pub waiting: usize,
    pub origin: Option<String>,
}

fn current_path(path: &str, sections: &[Section]) -> Option<&'static str> {
    sections
        .iter()
        .flat_map(|(_, links)| links)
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
                disabled=busy
                aria-busy=move || busy.get().then_some("true")
                on:click=move |_| press.run(())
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

/// A part of the menu at the side.
fn listed(name: AnyView, entries: Vec<AnyView>) -> AnyView {
    let title = classes([
        cs::side_navigation::SECTION_HEADER,
        cs::side_navigation::LABEL_TEXT,
    ]);
    let title = view! { <span class=title>{name}</span> };
    let list = classes([
        cs::side_navigation::LIST,
        cs::side_navigation::LIST_VARIANT_SECTION,
    ]);
    let entry = |entry| view! { <li class=cs::side_navigation::LIST_ITEM>{entry}</li> };
    let entries = entries.into_iter().map(entry).collect_view();
    let entries = view! { <ul class=list>{entries}</ul> };
    view! {
        <li class=cs::side_navigation::LIST_ITEM>
            {section(title.into_any(), entries.into_any())}
        </li>
    }
    .into_any()
}

/// The languages in the menu at the side.
fn languages(t: T) -> AnyView {
    let entry = move |locale: Locale| {
        let is_here = move || t.locale() == locale;
        let text = move || format!("{}{}", if is_here() { "✓ " } else { "" }, locale.name());
        view! {
            <button
                type="button"
                class=classes([cs::side_navigation::LINK, "bare"])
                lang=locale.code()
                aria-pressed=move || if is_here() { "true" } else { "false" }
                on:click=move |_| t.speak(locale)
            >
                {entry(text.into_any())}
            </button>
        }
        .into_any()
    };
    let entries = Locale::ALL.map(entry).into_iter().collect();
    listed(t.at("parts.language").into_any(), entries)
}

/// `tools` stand in the bar at the top, `places` in the menu at the side.
#[component]
pub fn Shell(
    #[prop(into)] title: Signal<String>,
    #[prop(into)] places: Signal<Vec<Section>>,
    #[prop(optional, into)] tools: ViewFn,
    #[prop(optional, into)] location: ViewFn,
    /// The languages are also at the end of the menu.
    #[prop(optional)]
    speaks: bool,
    children: Children,
) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    // The menu is there on a wide window and away on a narrow one, until somebody says otherwise.
    let menu = RwSignal::new(None);
    let tools_open = RwSignal::new(false);
    // On a phone the menu covers the screen, so choosing something closes it.
    Effect::new(move || {
        router.path();
        menu.update(|menu| *menu = menu.filter(|open| !open));
        tools_open.set(false);
    });
    // Where the words of the tools leave less than half of the title, their icons are enough.
    let bar = NodeRef::<html::Header>::new();
    Effect::new(move || {
        let Some(bar) = bar.get() else { return };
        if window().is_some() {
            let header = bar.clone();
            on_resize(&bar, move || {
                let _ = header.class_list().remove_1("tight");
                let title = header.query_selector("a > span").ok().flatten();
                if title.is_some_and(|title| title.scroll_width() > 2 * title.client_width()) {
                    let _ = header.class_list().add_1("tight");
                }
            });
        }
    });
    let class = move || {
        let menu = match menu.get() {
            Some(true) => "opened",
            Some(false) => "closed",
            None => "",
        };
        let tools = if tools_open.get() { "tools-open" } else { "" };
        classes(["shell", menu, tools])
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
            return view! { <a href=href class=class>{entry(t.text(place.name).into_any())}</a> }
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
    let opener = move |class: &'static str| {
        view! {
            <button
                type="button"
                class=class
                aria-label=t.at("parts.menu")
                aria-expanded=move || if menu.get() == Some(true) { "true" } else { "false" }
                on:click=move |_| menu.set(Some(true))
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
                <header class=cs::top_navigation::TOP_NAVIGATION node_ref=bar>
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
                            aria-label=t.at("parts.more")
                            aria-expanded=move || if tools_open.get() { "true" } else { "false" }
                            on:click=move |_| tools_open.update(|open| *open = !*open)
                        >
                            <Icon of=svg::ELLIPSIS />
                        </button>
                        <div class=classes([cs::top_navigation::UTILITIES, "tools"])>{tools.run()}</div>
                    </div>
                </header>
            </div>
            <div class="phone-bar">{move || {
                let sections = places.get();
                if !sections.is_empty() && sections.iter().all(|(name,_)|name.is_empty()) {
                    view! { <nav class="play-tabs" aria-label=t.at("parts.menu")>
                        {sections.into_iter().flat_map(|(_,links)|links).map(place).collect_view()}
                    </nav> }.into_any()
                } else {
                    opener("bare opener").into_any()
                }
            }}</div>
            <div class="body">
                {opener("opener reopener")} <nav class="side" aria-label=t.at("parts.menu")>
                    <div class="shut">
                        <Button
                            kind=Kind::Icon
                            icon=svg::ANGLE_LEFT
                            label=t.at("parts.close_menu")
                            press=move |()| menu.set(Some(false))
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
                                {speaks.then(|| languages(t))}
                            </ul>
                        </div>
                    </div>
                </nav>
                <main class="content stack">{children()}</main>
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
}
