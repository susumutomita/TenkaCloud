//! From the page that the server sends to the first screen.

use leptos::prelude::*;

use crate::browser::{report_panics, window};
use crate::http::{Api, Call};
use crate::session::Token;

/// What the server says about itself, read for the origin of the page.
async fn configure<C>(read: fn(&str, &str) -> Result<C, String>) -> Result<C, String> {
    let page = window().ok_or("There is no browser.")?;
    let origin = page.location().origin();
    let origin = origin.map_err(|_| "This page has no address.")?;
    let api = Api::new("", Token::Cookie);
    let answer = api
        .send::<serde_json::Value>(Call::get("runtime-config.json"))
        .await
        .map_err(|failure| failure.to_string())?;
    read(&answer.to_string(), &origin)
}

/// Cloudscape shows where the focus is only to those who move it with the keyboard.
fn show_focus() {
    let mark = |seen: Option<&str>| {
        let body = window().and_then(|page| page.document()?.body());
        let Some(body) = body else { return };
        // The page may be on its way out.
        let _ = match seen {
            Some(seen) => body.set_attribute("data-awsui-focus-visible", seen),
            None => body.remove_attribute("data-awsui-focus-visible"),
        };
    };
    // Both are listened to for as long as the page is there.
    let keys = window_event_listener(leptos::ev::keydown, move |_| mark(Some("true")));
    let mouse = window_event_listener(leptos::ev::mousedown, move |_| mark(None));
    std::mem::forget((keys, mouse));
}

/// Shows `page` with what `read` makes of the configuration.
pub fn start<C: 'static, V: IntoView + 'static>(
    read: fn(&str, &str) -> Result<C, String>,
    page: fn(Result<C, String>) -> V,
) {
    report_panics();
    show_focus();
    wasm_bindgen_futures::spawn_local(async move {
        let configured = configure(read).await;
        leptos::mount::mount_to_body(move || page(configured));
        // What the page showed until now.
        let waiting = window().and_then(|page| page.document()?.get_element_by_id("starting"));
        if let Some(waiting) = waiting {
            waiting.remove();
        }
    });
}
