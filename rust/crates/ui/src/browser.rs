//! The browser around a screen. Tests render screens without one, so everything here has an
//! answer for that.

use std::time::Duration;

use leptos::leptos_dom::helpers::{set_interval_with_handle, set_timeout_with_handle};
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

pub fn window() -> Option<web_sys::Window> {
    cfg!(target_arch = "wasm32").then(web_sys::window).flatten()
}

/// Says that the page stopped, above whatever it still shows. A module that panicked does nothing
/// any more, so nobody should wait for it.
pub fn report_panics() {
    std::panic::set_hook(Box::new(|panic| {
        web_sys::console::error_1(&panic.to_string().into());
        let body = window().and_then(|page| page.document()?.body());
        let words = "<p class=\"broken\" role=\"alert\">画面が止まりました。ページを読み込み直してください。 / This page stopped. Reload it.</p>";
        if let Some(body) = body {
            // There is nobody left to tell when this fails as well.
            let _ = body.insert_adjacent_html("afterbegin", words);
        }
    }));
}

/// What this browser keeps. A private window may refuse, which is never an error for the visitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Until somebody clears it.
    Always,
    /// Until this tab closes.
    Tab,
}

impl Kept {
    /// Each in-page preview has its own host. Its records must not outlive or cross tabs.
    pub fn for_host(in_page: bool) -> Self {
        if in_page { Self::Tab } else { Self::Always }
    }

    fn storage(self) -> Option<web_sys::Storage> {
        match self {
            Self::Always => window()?.local_storage(),
            Self::Tab => window()?.session_storage(),
        }
        .ok()?
    }

    pub fn get(self, key: &str) -> Option<String> {
        self.storage()?.get_item(key).ok()?
    }

    pub fn set(self, key: &str, value: &str) {
        if let Some(storage) = self.storage() {
            // It is typed or chosen again next time.
            let _ = storage.set_item(key, value);
        }
    }

    pub fn remove(self, key: &str) {
        if let Some(storage) = self.storage() {
            let _ = storage.remove_item(key);
        }
    }
}

/// Where this page comes from, like `https://play.example`.
pub fn origin() -> String {
    let origin = window().and_then(|window| window.location().origin().ok());
    origin.unwrap_or_default()
}

/// The value of a parameter in the address of this page.
pub fn query(name: &str) -> Option<String> {
    let search = window()?.location().search().ok()?;
    let text = search.trim_start_matches('?');
    let mut pairs = text.split('&').filter_map(|pair| pair.split_once('='));
    let (_, value) = pairs.find(|(key, _)| *key == name)?;
    tenkacloud_core::js::decode_uri_component(&value.replace('+', " "))
}

/// What the address of the page says behind the `#`: `#tab=teams` is `teams` for `tab`.
pub fn fragment(name: &str) -> Option<String> {
    let whole = window()?.location().hash().ok()?;
    let parts = whole.trim_start_matches('#').split('&');
    let found = parts.filter_map(|part| part.split_once('='));
    let mut found = found.filter(|(known, _)| *known == name);
    found.next().map(|(_, value)| value.to_owned())
}

/// Leaves for another page.
pub fn open_here(address: &str) {
    if let Some(window) = window() {
        // A screen embedded in the in-page host can ask its trusted parent to navigate
        // between its own screens. The ordinary host never installs this function.
        let handled = js_sys::Reflect::get(window.as_ref(), &"tenkacloudOpenHere".into())
            .ok()
            .and_then(|value| value.dyn_into::<js_sys::Function>().ok())
            .and_then(|open| open.call1(window.as_ref(), &address.into()).ok())
            .and_then(|answer| answer.as_bool())
            .unwrap_or(false);
        if !handled {
            let _ = window.location().assign(address);
        }
    }
}

/// A new tab that is empty until its address is known. A browser opens tabs only during a click,
/// and an address that has to be asked for first comes too late.
/// It closes again if it is not needed.
pub struct Tab(Option<web_sys::Window>);

impl Tab {
    /// Nothing, when the browser does not allow new tabs.
    pub fn open() -> Option<Self> {
        let opened = window()?.open_with_url_and_target("about:blank", "_blank");
        let tab = opened.ok().flatten()?;
        // The page that comes there must not reach this one.
        tab.set_opener(&wasm_bindgen::JsValue::NULL).ok()?;
        Some(Self(Some(tab)))
    }

    pub fn show(mut self, address: &str) {
        // Whoever closed it does not want it any more.
        let open = |tab: &web_sys::Window| !tab.closed().unwrap_or(true);
        if let Some(tab) = self.0.take().filter(open) {
            let _ = tab.location().replace(address);
        }
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        if let Some(tab) = &self.0 {
            let _ = tab.close();
        }
    }
}

/// Another site in a new tab, which learns nothing about this page.
pub fn open_apart(address: &str) {
    if let Some(window) = window() {
        let how = "noopener,noreferrer";
        let _ = window.open_with_url_and_target_and_features(address, "_blank", how);
    }
}

/// Scrolls as little as it takes to see what `selector` finds inside of an element.
pub fn reveal(inside: &web_sys::Element, selector: &str) {
    let options = web_sys::ScrollIntoViewOptions::new();
    options.set_block(web_sys::ScrollLogicalPosition::Nearest);
    options.set_inline(web_sys::ScrollLogicalPosition::Nearest);
    if let Some(found) = inside.query_selector(selector).ok().flatten() {
        found.scroll_into_view_with_scroll_into_view_options(&options);
    }
}

/// The same for the part of the page with this id.
pub fn reveal_part(id: &str) {
    let document = window().and_then(|window| window.document());
    if let Some(part) = document.and_then(|document| document.get_element_by_id(id)) {
        show(&part, false);
    }
}

/// Whether whoever looks at this page asked for less motion.
fn is_still() -> bool {
    let asked = window().and_then(|window| {
        let query = window.match_media("(prefers-reduced-motion: reduce)");
        query.ok().flatten()
    });
    asked.is_some_and(|asked| asked.matches())
}

/// Brings an element that has just come about into view: as little as it takes, or to the middle.
pub fn show(element: &web_sys::Element, middle: bool) {
    let options = web_sys::ScrollIntoViewOptions::new();
    options.set_behavior(if is_still() {
        web_sys::ScrollBehavior::Instant
    } else {
        web_sys::ScrollBehavior::Smooth
    });
    options.set_block(if middle {
        web_sys::ScrollLogicalPosition::Center
    } else {
        web_sys::ScrollLogicalPosition::Nearest
    });
    element.scroll_into_view_with_scroll_into_view_options(&options);
}

/// Gives the focus to what `selector` finds inside of an element.
pub fn focus(inside: &web_sys::Element, selector: &str) {
    let found = inside.query_selector(selector).ok().flatten();
    if let Some(element) = found.and_then(|found| found.dyn_into::<web_sys::HtmlElement>().ok()) {
        let _ = element.focus();
    }
}

/// Goes on to the right by so many pixels, or back when there are less than none.
pub fn scroll_by(element: &web_sys::Element, pixels: f64) {
    let options = web_sys::ScrollToOptions::new();
    options.set_left(pixels);
    options.set_behavior(web_sys::ScrollBehavior::Smooth);
    element.scroll_by_with_scroll_to_options(&options);
}

/// Runs `task` when the window gets another size or something in it is scrolled, for as long as
/// the part of the screen that asked for it exists.
pub fn on_move(task: impl Fn() + Clone + 'static) {
    const NAMES: [&str; 2] = ["resize", "scroll"];
    Effect::new(move || {
        let Some(window) = window() else { return };
        let heard = Closure::<dyn Fn()>::new(task.clone());
        for name in NAMES {
            let heard = heard.as_ref().unchecked_ref();
            // Only on the way down, the window hears what is scrolled inside of the page.
            let _ = window.add_event_listener_with_callback_and_bool(name, heard, true);
        }
        let heard = StoredValue::new_local((window, heard));
        on_cleanup(move || {
            heard.with_value(|(window, heard)| {
                for name in NAMES {
                    let heard = heard.as_ref().unchecked_ref();
                    let _ = window.remove_event_listener_with_callback_and_bool(name, heard, true);
                }
            });
        });
    });
}

/// Runs `task` now and whenever `element` gets another size, for as long as the part of the screen
/// that asked for it exists.
pub fn on_resize(element: &web_sys::Element, task: impl FnMut() + 'static) {
    let changed = Closure::<dyn FnMut()>::new(task);
    // Whoever watches something is told its size at once.
    if let Ok(watcher) = web_sys::ResizeObserver::new(changed.as_ref().unchecked_ref()) {
        watcher.observe(element);
        let kept = StoredValue::new_local((watcher, changed));
        on_cleanup(move || kept.with_value(|(watcher, _)| watcher.disconnect()));
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut out = vec![0; bytes];
    if let Some(crypto) = window().and_then(|window| window.crypto().ok()) {
        let _ = crypto.get_random_values_with_u8_array(&mut out);
    }
    tenkacloud_core::js::hex(&out)
}

/// Whether the text is on the clipboard now.
pub async fn copy(text: &str) -> bool {
    let Some(window) = window() else {
        return false;
    };
    let navigator = window.navigator();
    // Without HTTPS a browser has no clipboard for scripts, so the attribute may be missing.
    let clipboard = js_sys::Reflect::get(&navigator, &"clipboard".into());
    if clipboard.is_ok_and(|clipboard| clipboard.is_undefined()) {
        return false;
    }
    JsFuture::from(navigator.clipboard().write_text(text))
        .await
        .is_ok()
}

/// Lets the browser print what it shows.
pub fn print() {
    if let Some(window) = window() {
        let _ = window.print();
    }
}

/// Offers a text as a file.
pub fn download(name: &str, kind: &str, text: &str) {
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(kind);
    let parts = js_sys::Array::of1(&text.into());
    if let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &options) {
        save(name, &blob);
    }
}

/// Offers what is already a file.
pub fn save(name: &str, blob: &web_sys::Blob) -> bool {
    let offer = || {
        let document = window()?.document()?;
        let link: web_sys::HtmlAnchorElement =
            document.create_element("a").ok()?.dyn_into().ok()?;
        let address = web_sys::Url::create_object_url_with_blob(blob).ok()?;
        link.set_href(&address);
        link.set_download(name);
        link.click();
        // Some browsers read it a moment later.
        let forget = move || drop(web_sys::Url::revoke_object_url(&address));
        set_timeout(forget, Duration::from_secs(1));
        Some(())
    };
    offer().is_some()
}

/// Runs `task` again and again, for as long as the part of the screen that asked for it exists.
pub fn every(milliseconds: u64, task: impl Fn() + 'static) {
    let started = set_interval_with_handle(task, Duration::from_millis(milliseconds));
    if let Ok(timer) = started {
        on_cleanup(move || timer.clear());
    }
}

/// Whether this page is in front. Tests have no page, and none that is hidden.
pub fn is_seen() -> bool {
    window()
        .and_then(|window| window.document())
        .is_none_or(|document| !document.hidden())
}

/// Runs `task` once, unless the part of the screen that asked for it is gone by then.
pub fn after(milliseconds: i64, task: impl FnOnce() + 'static) {
    // A browser counts with 32 bits, and starts at once what is longer.
    let wait = milliseconds.clamp(0, i64::from(i32::MAX)).unsigned_abs();
    if let Ok(timer) = set_timeout_with_handle(task, Duration::from_millis(wait)) {
        on_cleanup(move || timer.clear());
    }
}

/// Waits. A program that is dropped in the meantime never continues.
pub async fn sleep(milliseconds: i32) {
    let slept = js_sys::Promise::new(&mut |done, _| {
        if let Some(window) = window() {
            let _ =
                window.set_timeout_with_callback_and_timeout_and_arguments_0(&done, milliseconds);
        }
    });
    let _ = JsFuture::from(slept).await;
}

/// The time now, renewed as long as the part of the screen that asked for it exists.
pub fn clock(milliseconds: u64) -> ReadSignal<i64> {
    let (now, set_now) = signal(crate::time::now());
    Effect::new(move || every(milliseconds, move || set_now.set(crate::time::now())));
    now
}
