//! The provider that the people of the organization sign in with.

use leptos::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use tenkacloud_ui::browser::origin;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Button, Check, Copy, Field, Kind, Line, Loading, Notice, Panel, Tone};

use crate::source::Source;
use crate::state::use_console;

const PATH: &str = "identity-provider";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Provider {
    configured: bool,
    issuer: String,
    client_id: String,
    has_client_secret: bool,
    participants: bool,
    /// An owner has signed in with it. From then on it cannot be another one.
    in_force: bool,
}

impl Provider {
    fn state(&self) -> (Tone, &'static str) {
        match (self.configured, self.in_force) {
            (false, _) => (Tone::Info, "members.identity_none"),
            (true, false) => (Tone::Info, "members.identity_waiting"),
            (true, true) => (Tone::Good, "members.identity_in_force"),
        }
    }
}

fn body(issuer: &str, client: &str, secret: &str, participants: bool) -> Option<Value> {
    let (issuer, client) = (issuer.trim(), client.trim());
    if issuer.is_empty() || client.is_empty() {
        return None;
    }
    let mut body = json!({ "issuer": issuer, "clientId": client, "participants": participants });
    if !secret.is_empty() {
        body["clientSecret"] = json!(secret);
    }
    Some(body)
}

#[component]
fn Form(source: Source<Provider>, known: Provider) -> impl IntoView {
    let t = use_t();
    let console = source.console;
    let text = |text: String| RwSignal::new(text);
    let (issuer, client) = (text(known.issuer), text(known.client_id));
    let secret = text(String::new());
    let participants = RwSignal::new(known.participants || !known.configured);
    let now = move |what: fn(&Provider) -> bool| {
        Signal::derive(move || source.value.with(|known| known.as_ref().is_some_and(what)))
    };
    let fixed = now(|known| known.in_force);
    let has_secret = now(|known| known.has_client_secret);
    let body = move || {
        let (issuer, client, secret) = (issuer.get(), client.get(), secret.get());
        body(&issuer, &client, &secret, participants.get())
    };
    let off = move || body().is_none() || source.off().get();
    let save = move |()| {
        let Some(body) = untrack(body) else {
            return;
        };
        source.attempt(async move {
            console.tell(Call::put(PATH).json(body)).await?;
            secret.try_set(String::new());
            Ok(())
        });
    };
    let about_secret = Signal::derive(move || {
        t.text(match has_secret.get() {
            true => "members.client_secret_kept",
            false => "members.client_secret_hint",
        })
    });
    let state = move || {
        let (tone, key) = source
            .value
            .with(|known| known.as_ref().map(Provider::state))?;
        Some(view! { <Notice tone=tone>{t.text(key)}</Notice> })
    };
    let back = [origin(), console.config().portal].map(|address| {
        let address = format!("{address}/auth/callback");
        view! {
            <div class="row">
                <code>{address.clone()}</code>
                <Copy text=Signal::stored(address) />
            </div>
        }
    });
    view! {
        {state}
        <Field label=t.at("members.issuer_label") about=t.at("members.issuer_hint")>
            <Line
                text=issuer
                off=fixed
                example=Signal::stored("https://login.example.com/tenant/v2.0".to_owned())
            />
        </Field>
        <Field label=t.at("members.client_id_label")>
            <Line text=client off=fixed />
        </Field>
        <Field label=t.at("members.client_secret_label") about=about_secret>
            <Line text=secret kind="password" />
        </Field>
        <Check on=participants change=move |on| participants.set(on)>
            {t.at("members.participants_too")}
        </Check>
        <Field
            label=t.at("members.redirect_label")
            about=t.at("members.redirect_hint")
            group=true
        >
            <div class="stack tight">{back}</div>
        </Field>
        <div class="row">
            <Button
                kind=Kind::Primary
                off=Signal::derive(off)
                busy=source.busy
                press=save
            >
                {t.at("members.save_identity")}
            </Button>
        </div>
    }
}

#[component]
pub fn Identity() -> impl IntoView {
    let source = Source::<Provider>::new(use_console(), None, || Call::get(PATH));
    let known = Memo::new(move |_| source.value.with(Option::is_some));
    // What somebody types stays when the server is asked again.
    let form = move || match source.value.get_untracked() {
        Some(provider) if known.get() => view! { <Form source=source known=provider /> }.into_any(),
        _ if source.error().is_some() => ().into_any(),
        _ => view! { <Loading /> }.into_any(),
    };
    view! {
        <Panel>
            {source.trouble()}
            {form}
        </Panel>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn sends_a_secret_only_when_there_is_a_new_one() {
        assert_eq!(body("https://a.example", " ", "", true), None);
        let kept = json!({ "issuer": "https://a.example", "clientId": "c", "participants": false });
        assert_eq!(body("https://a.example ", "c", "", false), Some(kept));
        let new = body("https://a.example", "c", "s", true).expect("a body");
        assert_eq!(new["clientSecret"], "s");
    }

    #[test]
    fn a_provider_in_force_is_not_changed() {
        screen(|shown| {
            let source = Source::<Provider>::new(shown.console, None, || Call::get(PATH));
            let page = |provider: Value| {
                let provider: Provider = serde_json::from_value(provider).expect("a provider");
                source.value.set(Some(provider.clone()));
                view! { <Form source=source known=provider /> }.to_html()
            };
            let none = page(json!({ "configured": false }));
            assert!(none.contains("まだサインインできません") && none.contains("checked"));
            assert!(none.contains("http://127.0.0.1:4320/auth/callback"));
            let in_force = page(json!({
                "configured": true, "issuer": "https://a.example", "clientId": "c",
                "hasClientSecret": true, "participants": false, "inForce": true,
            }));
            assert!(
                in_force.contains("変更できません")
                    && in_force.contains("保存済みです。変更しない")
            );
            assert!(in_force.contains("disabled"));
        });
    }
}
