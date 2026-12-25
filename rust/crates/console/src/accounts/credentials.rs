//! The credentials of single teams for clouds other than AWS.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::Value;
use tenkacloud_ui::http::{Call, Failure, path};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Field, Kind, Line, Notice, Tone};

use crate::source::Source;
use crate::state::use_console;

/// Whom Google Cloud has to trust. A server without an AWS account has nobody.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Trusted {
    identity: Option<String>,
}

fn is_slug(name: &str) -> bool {
    let known = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-');
    (1..=63).contains(&name.len()) && name.bytes().all(known)
}

/// Why the server refused, with everything it says about single fields.
fn explain(t: T, failure: &Failure) -> String {
    match failure.reason() {
        Some("team_credential_limit_reached") => {
            let limit = failure.detail("limit").map(Value::to_string);
            let limit = [("limit", limit.unwrap_or_default())];
            t.fill("team_cloud_credentials.limit_reached", limit)
        }
        Some("team_credential_in_use") => t.text("team_cloud_credentials.in_use"),
        Some("validation_failed") => {
            let issues = failure.detail("issues").and_then(Value::as_array);
            let issue = |issue: &Value| {
                let field = issue["path"][0].as_str();
                let field = field.map_or_else(String::new, |field| format!("{field}: "));
                format!("{field}{}", issue["message"].as_str().unwrap_or_default())
            };
            let issues: Vec<_> = issues.into_iter().flatten().map(issue).collect();
            let what = [("issues", issues.join(" / "))];
            t.fill("team_cloud_credentials.refused", what)
        }
        _ => failure.to_string(),
    }
}

#[component]
fn GoogleIdentity() -> impl IntoView {
    let t = use_t();
    let place = || Call::get("admin/team-cloud-credentials/gcp");
    let trusted = Source::<Trusted>::new(use_console(), None, place);
    let shown = move || match trusted.value.get()?.identity {
        Some(identity) => {
            let identity = RwSignal::new(identity);
            Some(
                view! {
                    <Field
                        label=t.at("team_cloud_credentials.google_identity_label")
                        about=t.at("team_cloud_credentials.google_identity_description")
                    >
                        <input type="text" readonly=true prop:value=identity value=identity />
                    </Field>
                }
                .into_any(),
            )
        }
        None => Some(
            view! {
                <Notice tone=Tone::Warning>
                    {t.at("team_cloud_credentials.google_identity_missing")}
                </Notice>
            }
            .into_any(),
        ),
    };
    view! {
        {trusted.trouble()}
        {shown}
    }
}

/// Registers, checks and removes them for one of these clouds.
#[component]
pub fn Credentials(cloud: &'static str, busy: RwSignal<bool>) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let (team, secret) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let failed = RwSignal::new(None::<String>);
    let said = RwSignal::new(None::<String>);
    let wrong = move || {
        let is_wrong = team.with(|team| !team.is_empty() && !is_slug(team));
        is_wrong.then(|| t.text("team_cloud_credentials.team_invalid"))
    };
    let ready = move || team.with(|team| is_slug(team)) && console.is_owner() && !busy.get();
    let place = move || {
        let team = team.get_untracked();
        path(["admin", "team-cloud-credentials", cloud, &team])
    };
    // Sends it, and says what its answer means.
    let run = move |call: Call, means: fn(&Value) -> &'static str| {
        busy.set(true);
        failed.set(None);
        said.set(None);
        spawn_local(async move {
            match console.send::<Value>(call).await {
                Ok(answer) => {
                    let means = means(&answer);
                    if means == "team_cloud_credentials.registered" {
                        secret.try_set(String::new());
                    }
                    said.try_set(Some(t.text(means)));
                }
                Err(failure) => drop(failed.try_set(Some(explain(t, &failure)))),
            }
            busy.try_set(false);
        });
    };
    let register = move |()| match serde_json::from_str(&secret.get_untracked()) {
        Ok(credential) => run(
            Call::put(place()).json(credential),
            |_| "team_cloud_credentials.registered",
        ),
        Err(_) => failed.set(Some(t.text("team_cloud_credentials.invalid_json"))),
    };
    let check = move |()| {
        run(Call::get(place()), |answer| {
            match answer["registered"].as_bool() {
                Some(true) => "team_cloud_credentials.status_registered",
                _ => "team_cloud_credentials.status_unregistered",
            }
        })
    };
    let revoke = move |()| run(Call::delete(place()), |_| "team_cloud_credentials.revoked");
    let help = match cloud {
        "gcp" => "team_cloud_credentials.setup_help_gcp",
        "azure" => "team_cloud_credentials.setup_help_azure",
        _ => "team_cloud_credentials.setup_help_sakura",
    };
    let not_ready = Signal::derive(move || !ready());
    let nothing =
        Signal::derive(move || !ready() || secret.with(|secret| secret.trim().is_empty()));
    view! {
        <p class="faint">{t.at("team_cloud_credentials.description")}</p>
        {(cloud == "gcp").then(|| view! { <GoogleIdentity /> })}
        <Field
            label=t.at("team_cloud_credentials.team_label")
            about=t.at("team_cloud_credentials.team_description")
            wrong=Signal::derive(wrong)
        >
            <Line text=team off=busy example=Signal::stored("team-a".to_owned()) />
        </Field>
        <Field
            label=t.at("team_cloud_credentials.credential_label")
            about=t.at(help)
            note=t.at("team_cloud_credentials.setup_help_ssm_note")
        >
            <textarea
                rows="6"
                autocomplete="off"
                spellcheck="false"
                placeholder="{ }"
                prop:value=secret
                on:input=move |event| secret.set(event_target_value(&event))
            ></textarea>
        </Field>
        <div role="status">
            {move || failed.get().map(|why| view! { <Notice tone=Tone::Bad>{why}</Notice> })}
            {move || said.get().map(|said| view! { <Notice tone=Tone::Good>{said}</Notice> })}
        </div>
        <div class="row">
            <Button kind=Kind::Primary off=nothing busy=busy press=register>
                {t.at("team_cloud_credentials.register_button")}
            </Button>
            <Button off=not_ready press=check>{t.at("team_cloud_credentials.status_button")}</Button>
            <Button off=not_ready press=revoke>
                {t.at("team_cloud_credentials.revoke_button")}
            </Button>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn says_why_a_credential_is_refused() {
        screen(|shown| {
            let explain = |status, body| {
                let failure = Failure::Refused {
                    status,
                    body,
                    text: String::new(),
                };
                explain(shown.t, &failure)
            };
            let limit = json!({ "error": "team_credential_limit_reached", "limit": 99 });
            assert!(explain(409, limit).contains("99"));
            let issues = json!([{ "path": ["clientId"], "message": "Too long." }, { "path": [], "message": "No." }]);
            let refused = explain(
                400,
                json!({ "error": "validation_failed", "issues": issues }),
            );
            assert!(refused.contains("clientId: Too long. / No."), "{refused}");
            assert!(explain(409, json!({ "error": "team_credential_in_use" })).contains("撤収"));
            assert_eq!(
                explain(500, json!({ "message": "Down." })),
                "API 500: Down."
            );
        });
        assert!(is_slug("team-1") && !is_slug("Team") && !is_slug(""));
    }

    #[test]
    fn asks_for_what_the_cloud_needs() {
        screen(|_| {
            let page = |cloud| {
                let busy = RwSignal::new(false);
                view! { <Credentials cloud=cloud busy=busy /> }.to_html()
            };
            assert!(page("azure").contains("azureTenantId"));
            assert!(page("gcp").contains("wifAudience"));
            assert!(page("sakura").contains("accessTokenSecret"));
        });
    }
}
