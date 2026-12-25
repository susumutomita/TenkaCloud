//! The frame around every screen: the bar at the top and the menu at the side.

use leptos::html;
use leptos::prelude::*;

use crate::brand::Brand;
use crate::i18n::{Locale, use_t};
use crate::router::{Link, use_router};

/// A place the menu leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: &'static str,
    pub name: &'static str,
    /// How much is waiting there.
    pub waiting: usize,
}

impl Place {
    pub fn new(path: &'static str, name: &'static str) -> Self {
        Self {
            path,
            name,
            waiting: 0,
        }
    }
}

/// The key of a heading and what is below it.
pub type Section = (&'static str, Vec<Place>);

fn leads_here(place: &str, path: &str) -> bool {
    path == place || (place != "/" && path.starts_with(&format!("{place}/")))
}

/// A menu that opens below its button.
#[component]
pub fn Menu(
    #[prop(into)] label: Signal<String>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    /// Texts and what they do.
    #[prop(into)]
    items: Signal<Vec<(String, Callback<()>)>>,
) -> impl IntoView {
    let element = NodeRef::<html::Details>::new();
    // The focus also leaves when another screen takes the place of this one.
    let there = move || element.try_get_untracked().flatten();
    let close = move || {
        if let Some(menu) = there() {
            menu.set_open(false);
        }
    };
    let leave = move |event: leptos::ev::FocusEvent| {
        use wasm_bindgen::JsCast;
        let next = event.related_target();
        let next = next.and_then(|next| next.dyn_into::<web_sys::Node>().ok());
        if let Some(menu) = there()
            && !menu.contains(next.as_ref())
        {
            menu.set_open(false);
        }
    };
    let item = move |(text, act): (String, Callback<()>)| {
        view! {
            <button
                type="button"
                on:click=move |_| {
                    close();
                    act.run(());
                }
            >
                {text}
            </button>
        }
    };
    view! {
        <details
            class="menu"
            node_ref=element
            on:focusout=leave
            on:keydown=move |event| {
                if event.key() == "Escape" {
                    close();
                }
            }
        >
            <summary class="button plain" title=about>{label}</summary>
            <div>{move || items.get().into_iter().map(item).collect_view()}</div>
        </details>
    }
}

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

/// `tools` stand in the bar at the top, `places` in the menu at the side.
#[component]
pub fn Shell(
    #[prop(into)] title: String,
    #[prop(into)] places: Signal<Vec<Section>>,
    #[prop(optional, into)] tools: ViewFn,
    children: Children,
) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let opened = RwSignal::new(false);
    // On a phone the menu covers the screen, so choosing something closes it.
    Effect::new(move || {
        router.path();
        opened.set(false);
    });
    let place = move |place: Place| {
        let here = move || leads_here(place.path, &router.path());
        let waiting = (place.waiting > 0).then(|| match place.waiting {
            ..100 => place.waiting.to_string(),
            _ => "99+".into(),
        });
        view! {
            <li class:here=here>
                <Link to=place.path>
                    {t.text(place.name)}
                    {waiting.map(|count| view! { <span class="badge bad">{count}</span> })}
                </Link>
            </li>
        }
    };
    let section = move |(name, places): Section| {
        view! {
            <h2>{t.text(name)}</h2>
            <ul>{places.into_iter().map(place).collect_view()}</ul>
        }
    };
    view! {
        <div class="shell" class:menu-open=opened>
            <header class="bar">
                <button
                    type="button"
                    class="opener"
                    aria-label=t.at("parts.menu")
                    aria-expanded=move || if opened.get() { "true" } else { "false" }
                    on:click=move |_| opened.update(|opened| *opened = !*opened)
                >
                    "☰"
                </button>
                <Link to="/" class="home">
                    <Brand title=title />
                </Link>
                <div class="tools">{tools.run()} <Languages /></div>
            </header>
            <nav class="side" aria-label=t.at("parts.menu")>
                {move || places.get().into_iter().map(section).collect_view()}
            </nav>
            <main class="content stack">{children()}</main>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_place_a_screen_belongs_to() {
        assert!(leads_here("/problems", "/problems/a"));
        assert!(leads_here("/", "/"));
        assert!(!leads_here("/", "/problems"));
        assert!(!leads_here("/problems", "/problems-old"));
    }
}
