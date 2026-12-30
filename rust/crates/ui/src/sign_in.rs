//! Signing in with the account of an organization.

use leptos::prelude::*;
use serde_json::{Value, json};

use crate::browser::{self, Kept, window};
use crate::http::{Api, Call, Failure};
use crate::i18n::use_t;
use crate::session::Token;

const INVITATION: &str = "tcin1.";
const ORGANIZATION: &str = "TenkaCloud.organization";

/// Which of the two applications somebody signs in to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Host,
    Portal,
}

impl Door {
    fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Portal => "portal",
        }
    }
}

pub fn is_invitation(text: &str) -> bool {
    text.starts_with(INVITATION)
}

/// The invitation or key that a link carries behind `#invite=`, where no server sees it. It is
/// taken out of the address at once, so that the history does not keep it.
pub fn take_invite() -> Option<String> {
    take_fragment(read_invite)
}

pub fn take_startup() -> Option<String> {
    take_fragment(|hash| hash.strip_prefix("#open=").map(str::to_owned))
}

fn take_fragment(read: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    let window = window()?;
    let hash = window.location().hash().ok()?;
    let invite = read(&hash)?;
    let place = window.location().pathname().ok()? + &window.location().search().ok()?;
    let history = window.history().ok()?;
    let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&place));
    Some(invite)
}

fn read_invite(hash: &str) -> Option<String> {
    let mut pairs = hash.trim_start_matches('#').split('&');
    let value = pairs.find_map(|pair| pair.strip_prefix("invite="))?;
    let value = tenkacloud_core::js::decode_uri_component(&value.replace('+', " "))?;
    Some(value.trim().to_owned()).filter(|value| !value.is_empty())
}

/// Ends the session that a cookie stands for.
pub async fn sign_out(base: &str, door: Door) -> Result<(), Failure> {
    let api = Api::new(base, Token::Cookie);
    let _: Value = api
        .send(Call::post(format!("{}/sign-out", door.name())))
        .await?;
    Ok(())
}

/// Leaves for the sign-in page of the organization, or says why that is not possible.
async fn leave(base: &str, door: Door, text: &str) -> Result<(), String> {
    let (organization, body) = match text.strip_prefix(INVITATION) {
        Some(rest) => {
            let organization = rest.split('-').next().unwrap_or_default().to_owned();
            (organization, json!({ "invitation": text }))
        }
        None => {
            let organization = text.to_lowercase();
            (
                organization.clone(),
                json!({ "organization": organization }),
            )
        }
    };
    let call = Call::post(format!("{}/sign-in", door.name())).json(body);
    let answer = match Api::new(base, Token::Cookie).send::<Value>(call).await {
        Ok(answer) => answer,
        Err(failure) if failure.status() == 429 => return Err("too_many".into()),
        Err(failure) => {
            let kind = failure.detail("kind").and_then(Value::as_str);
            return Err(kind.unwrap_or("failed").into());
        }
    };
    let location = answer.get("location").and_then(Value::as_str);
    let location = location.filter(|to| to.starts_with("https://") || to.starts_with("http://"));
    let location = location.ok_or("failed")?;
    if !organization.is_empty() {
        Kept::Always.set(ORGANIZATION, &organization);
    }
    browser::open_here(location);
    Ok(())
}

/// It goes on from here.
#[component]
pub fn Arrow() -> impl IntoView {
    view! {
        <svg class="arrow" width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden="true">
            <path
                d="M9 6l6 6-6 6"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
            />
        </svg>
    }
}

#[component]
pub fn OrganizationSignIn(
    #[prop(into)] base: String,
    door: Door,
    /// The invitation of a link that was opened.
    #[prop(into)]
    invitation: Signal<Option<String>>,
) -> impl IntoView {
    let t = use_t();
    let text = RwSignal::new(Kept::Always.get(ORGANIZATION).unwrap_or_default());
    let busy = RwSignal::new(false);
    // The organization's service sends whoever it refused back here.
    let failure = RwSignal::new(browser::query("sign-in"));
    let take = move || {
        if let Some(invitation) = invitation.get() {
            text.set(invitation);
        }
    };
    take();
    Effect::new(take);
    let ready = move || !busy.get() && !text.with(|text| text.trim().is_empty());
    let submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        if !ready() {
            return;
        }
        busy.set(true);
        failure.set(None);
        let base = base.clone();
        leptos::task::spawn_local(async move {
            let text = text.get_untracked();
            // While the page leaves, the form stays as it is.
            if let Err(reason) = leave(&base, door, text.trim()).await {
                failure.set(Some(reason));
                busy.set(false);
            }
        });
    };
    let said = move || {
        let reason = failure.get()?;
        let key = format!("organization_sign_in.{reason}");
        let key = if t.has(&key) {
            &key
        } else {
            "organization_sign_in.failed"
        };
        Some(view! {
            <div class="error-line" role="alert">
                <span class="x">"!"</span>
                {t.text(key)}
            </div>
        })
    };
    let class = match door {
        Door::Host => "sso",
        Door::Portal => "submit",
    };
    let action = move || {
        t.text(if busy.get() {
            "organization_sign_in.redirecting"
        } else {
            "organization_sign_in.submit"
        })
    };
    view! {
        <form on:submit=submit novalidate>
            {said}
            <label class="field">
                <span class="label">{t.at("organization_sign_in.field")}</span>
                <span class="input">
                    <input
                        type="text"
                        prop:value=text
                        spellcheck="false"
                        autocapitalize="none"
                        autocomplete="off"
                        disabled=busy
                        on:input=move |event| text.set(event_target_value(&event))
                    />
                </span>
            </label>
            <button type="submit" class=class disabled=move || !ready()>
                {action} {(door == Door::Host).then(|| view! { <Arrow /> })}
            </button>
            <div class="note">
                <span class="ic">"i"</span>
                <p>{t.at("organization_sign_in.hint")}</p>
            </div>
        </form>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_invitation_in_a_link() {
        let read = |hash: &str| read_invite(hash);
        assert_eq!(
            read("#invite=tcin1.acme-x%2By"),
            Some("tcin1.acme-x+y".into())
        );
        assert_eq!(read("#a=1&invite=key"), Some("key".into()));
        assert_eq!(read("#invite="), None);
        assert_eq!(read("#invited=x"), None);
        assert_eq!(read(""), None);
        assert!(is_invitation("tcin1.acme-x"));
        assert!(!is_invitation("acme"));
    }
}
