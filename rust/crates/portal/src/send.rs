//! Transfer a team invitation only on an explicit request before sign-in.
use leptos::{prelude::*, task::spawn_local};
use tenkacloud_ui::{browser, i18n::use_t};
use wasm_bindgen::{JsCast, JsValue};

fn method(object: &JsValue, name: &str) -> Option<js_sys::Function> {
    js_sys::Reflect::get(object, &name.into())
        .ok()?
        .dyn_into()
        .ok()
}

// A LAN page served over HTTP has no asynchronous Clipboard API.
fn copy_selection(url: &str) -> Option<bool> {
    let document = browser::window()?.document()?;
    let field = document
        .create_element("textarea")
        .ok()?
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .ok()?;
    field.set_read_only(true);
    field.set_value(url);
    document.body()?.append_child(&field).ok()?;
    field.select();
    let result = method(&document, "execCommand")
        .and_then(|copy| copy.call1(&document, &"copy".into()).ok())
        .and_then(|value| value.as_bool());
    field.remove();
    result
}

async fn send(url: &str) -> &'static str {
    if browser::origin().starts_with("https://")
        && let Some(window) = browser::window()
        && window.is_secure_context()
    {
        let nav = window.navigator();
        if let Some(share) = method(&nav, "share") {
            let data = web_sys::ShareData::new();
            data.set_url(url);
            if let Ok(promise) = share.call1(&nav, &data)
                && let Ok(promise) = promise.dyn_into::<js_sys::Promise>()
            {
                return if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                    "transfer.sent"
                } else {
                    "transfer.cancelled"
                };
            }
        }
        if browser::copy(url).await {
            return "transfer.copied";
        }
    }
    if copy_selection(url) == Some(true) {
        "transfer.copied"
    } else {
        "transfer.manual"
    }
}

#[component]
pub fn Transfer(key: String) -> impl IntoView {
    let t = use_t();
    let key = tenkacloud_core::js::encode_uri_component(&key);
    let link = StoredValue::new(format!("{}/login#invite={key}", browser::origin()));
    let status = RwSignal::new(None::<&'static str>);
    let share = move |_| {
        spawn_local(async move {
            let message = send(&link.get_value()).await;
            status.try_set(Some(message));
        })
    };
    view! {
        <div class="invite-transfer">
            <button type="button" on:click=share>{t.at("transfer.send")}</button>
            <div role="status">{move ||status.get().map(|message|t.text(message))}</div>
            {move ||(status.get()==Some("transfer.manual")).then(||view!{<textarea readonly autocomplete="off" aria-label=t.at("transfer.send") prop:value=link.get_value()></textarea>})}
        </div>
    }
}
