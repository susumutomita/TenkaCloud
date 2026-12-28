//! Which screen the address asks for.

use leptos::ev::{self, MouseEvent};
use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use wasm_bindgen::JsValue;

use crate::browser::window;

#[derive(Clone, Copy)]
pub struct Router {
    path: RwSignal<String>,
    /// What every address of this application begins with, without the last slash.
    base: StoredValue<String>,
}

/// Where the page says that its addresses begin: `<base href="/portal-demo/">`.
fn base() -> String {
    let named = || {
        let document = window()?.document()?;
        let base = document.query_selector("base[href]").ok()??;
        base.get_attribute("href")
    };
    let base = named().unwrap_or_default();
    base.trim_end_matches('/').to_owned()
}

fn within(base: &str, address: &str) -> String {
    match address.strip_prefix(base).unwrap_or(address) {
        "" => "/".into(),
        path => path.into(),
    }
}

impl Router {
    pub fn provide() -> Self {
        let base = base();
        let path = window().and_then(|window| window.location().pathname().ok());
        let path = within(&base, &path.unwrap_or_else(|| "/".into()));
        let router = Self::at(&path);
        router.base.set_value(base);
        Effect::new(move || {
            let listener = window_event_listener(ev::popstate, move |_| {
                let path = window().and_then(|window| window.location().pathname().ok());
                let base = router.base.get_value();
                router.path.set(within(&base, &path.unwrap_or_default()));
            });
            on_cleanup(move || listener.remove());
        });
        router
    }

    /// Begins at a path, whatever the address of the page is.
    pub fn at(path: &str) -> Self {
        let router = Self {
            path: RwSignal::new(path.to_owned()),
            base: StoredValue::new(String::new()),
        };
        provide_context(router);
        router
    }

    pub fn path(self) -> String {
        self.path.get()
    }

    /// The parts of the path: `/problems/a%20b` is `["problems", "a b"]`.
    pub fn parts(self) -> Vec<String> {
        parts(&self.path())
    }

    pub fn address(self, path: &str) -> String {
        format!("{}{path}", self.base.get_value())
    }

    fn move_to(self, path: &str, keep: bool) {
        let address = self.address(path);
        if let Some(history) = window().and_then(|window| window.history().ok()) {
            // Only an address of another site is refused.
            let _ = if keep {
                history.push_state_with_url(&JsValue::NULL, "", Some(&address))
            } else {
                history.replace_state_with_url(&JsValue::NULL, "", Some(&address))
            };
        }
        let path = path.split(['?', '#']).next().unwrap_or("/");
        if self.path.get_untracked() != path {
            self.path.set(path.to_owned());
            if let Some(window) = window() {
                window.scroll_to_with_x_and_y(0.0, 0.0);
            }
        }
    }

    pub fn go(self, path: &str) {
        let here = self.path.get_untracked();
        match (part_of(&here, path), window()) {
            // Only this way the browser tells the screen that another part of it is asked for.
            (Some(part), Some(window)) => {
                let _ = window.location().set_hash(part);
            }
            _ => self.move_to(path, true),
        }
    }

    /// Goes there without leaving this place in the history.
    pub fn replace(self, path: &str) {
        self.move_to(path, false);
    }
}

/// The part of this screen that the path leads to, `#tab=teams`.
fn part_of<'a>(here: &str, path: &'a str) -> Option<&'a str> {
    let (screen, part) = path.split_once('#')?;
    (screen == here).then_some(part)
}

fn parts(path: &str) -> Vec<String> {
    let parts = path.split('/').filter(|part| !part.is_empty());
    parts
        .map(|part| {
            tenkacloud_core::js::decode_uri_component(part).unwrap_or_else(|| part.to_owned())
        })
        .collect()
}

pub fn use_router() -> Router {
    expect_context()
}

/// Whether the visitor wants the link opened here, not in another tab.
pub fn opens_here(event: &MouseEvent) -> bool {
    event.button() == 0
        && !event.meta_key()
        && !event.ctrl_key()
        && !event.shift_key()
        && !event.alt_key()
}

/// A link to another screen of this application.
#[component]
pub fn Link(
    #[prop(into)] to: String,
    /// Without one, it looks as links do.
    #[prop(optional, into)]
    class: Option<TextProp>,
    /// It leads to where the visitor is.
    #[prop(optional, into)]
    current: Signal<bool>,
    children: Children,
) -> impl IntoView {
    let router = use_router();
    let address = router.address(&to);
    let class = class.unwrap_or_else(|| crate::parts::link().into());
    view! {
        <a
            href=address
            class=move || class.get()
            aria-current=move || current.get().then_some("page")
            on:click=move |event| {
                if opens_here(&event) {
                    event.prevent_default();
                    router.go(&to);
                }
            }
        >
            {children()}
        </a>
    }
}

/// Goes to another screen as soon as it is shown.
#[component]
pub fn Redirect(#[prop(into)] to: String) -> impl IntoView {
    let router = use_router();
    Effect::new(move || router.replace(&to));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_parts_of_an_address() {
        assert_eq!(within("/portal-demo", "/portal-demo/problems"), "/problems");
        assert_eq!(within("/portal-demo", "/portal-demo"), "/");
        assert_eq!(within("", "/problems"), "/problems");
        assert_eq!(parts("/problems/a%20b/"), ["problems", "a b"]);
        assert_eq!(
            part_of("/events/a", "/events/a#tab=teams"),
            Some("tab=teams")
        );
        assert_eq!(part_of("/events/b", "/events/a#tab=teams"), None);
        assert_eq!(part_of("/events/a", "/events/a"), None);
        assert!(parts("/").is_empty());
    }

    #[test]
    fn follows_links() {
        let owner = Owner::new();
        owner.with(|| {
            let router = Router::at("/");
            router.go("/problems?all=1");
            assert_eq!(router.path(), "/problems");
            let link = view! { <Link to="/scoreboard">"Scores"</Link> }.to_html();
            let looks = crate::parts::link();
            let expected = format!(r#"<a href="/scoreboard" class="{looks}">Scores</a>"#);
            assert_eq!(link, expected);
        });
    }
}
