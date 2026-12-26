//! What the owner of an AWS account needs to let this server in.

use leptos::prelude::*;
use serde::Deserialize;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{Copy, External, Field, Fold, Kind, More, Notice, Tone};

const GUIDE: &str =
    "https://github.com/susumutomita/TenkaCloud/blob/main/infrastructure/templates/README.md";
const TEMPLATE: &str = "https://raw.githubusercontent.com/susumutomita/TenkaCloud/main/infrastructure/templates/competitor-bootstrap.yaml";

/// The role that this server enters an account with, unless somebody gave it another name.
pub const ROLE: &str = "TenkaCloud-local-host-deploy-Role";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trust {
    /// The account of this server.
    #[serde(rename = "tenkaCloudAccountId")]
    pub operator: String,
    /// Missing where nobody has to prepare anything.
    pub external_id: Option<String>,
}

/// The parameters of the template.
#[derive(Clone, Debug, PartialEq)]
pub struct Handout {
    operator: String,
    external_id: String,
    role: String,
}

impl Handout {
    pub fn new(trust: Trust, role: String) -> Option<Self> {
        Some(Self {
            external_id: trust.external_id?,
            operator: trust.operator,
            role,
        })
    }

    /// Everything in one message to a competitor.
    fn message(&self) -> String {
        [
            "TenkaCloud competitor bootstrap",
            &format!("TenkaCloudAccountId: {}", self.operator),
            &format!("ExternalId: {}", self.external_id),
            &format!("RoleName: {}", self.role),
            &format!("Download competitor-bootstrap.yaml: {TEMPLATE}"),
            &format!("Organizations StackSets or individual-account setup: {GUIDE}"),
            "Use the same template and all 3 parameters. Deploy the bootstrap in only one region per account; IAM roles are global.",
            "Without Organizations, create the stack manually in each competitor AWS account. After either setup path, ask the organizer to verify the roles.",
        ]
        .join("\n")
    }
}

/// Where all of this is explained.
#[component]
pub fn Guide() -> impl IntoView {
    let t = use_t();
    view! { <External to=GUIDE>{t.at("competitor_accounts.bootstrap_guide_link")}</External> }
}

#[component]
pub fn Handed(handout: Handout) -> impl IntoView {
    let t = use_t();
    let message = Signal::stored(handout.message());
    let steps = [
        "competitor_accounts.host_secret_step_1",
        "competitor_accounts.secret_modal_step_2",
    ];
    let steps = steps.map(|key| view! { <li>{t.at(key)}</li> });
    let value = |name: &'static str, value: String| {
        view! {
            <Field label=Signal::stored(name.to_owned()) group=true>
                <div class="row">
                    <code>{value.clone()}</code>
                    <Copy text=Signal::stored(value) />
                </div>
            </Field>
        }
    };
    let values = StoredValue::new([
        ("TenkaCloudAccountId", handout.operator),
        ("ExternalId", handout.external_id),
        ("RoleName", handout.role),
    ]);
    view! {
        <Notice
            tone=Tone::Warning
            title=t.at("competitor_accounts.host_secret_warning_header")
        >
            {t.at("competitor_accounts.host_secret_warning_body")}
        </Notice>
        <Copy
            text=message
            label=t.at("competitor_accounts.host_secret_copy_all")
            kind=Kind::Primary
        />
        <Field label=t.at("competitor_accounts.secret_modal_steps_header") group=true>
            <ol>{steps}</ol>
        </Field>
        <More title=t.at("competitor_accounts.secret_modal_manual_header") look=Fold::Frame>
            {values.get_value().map(|(name, text)| value(name, text))}
            <Field label=t.at("competitor_accounts.secret_modal_template_label") group=true>
                <External to=TEMPLATE>"competitor-bootstrap.yaml"</External>
            </Field>
            <p class="faint small">{t.at("competitor_accounts.secret_modal_manual_hint")}</p>
        </More>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::screen;

    #[test]
    fn tells_a_competitor_everything_at_once() {
        let trust = |external_id: Option<&str>| Trust {
            operator: "999999999999".into(),
            external_id: external_id.map(str::to_owned),
        };
        // A Simulator needs none of it.
        assert_eq!(Handout::new(trust(None), ROLE.into()), None);
        let handout = Handout::new(trust(Some("secret")), ROLE.into()).expect("a handout");
        let message = handout.message();
        let all = "TenkaCloudAccountId: 999999999999\nExternalId: secret\nRoleName: TenkaCloud-local-host-deploy-Role\n";
        assert!(message.contains(all) && message.contains(TEMPLATE) && message.contains(GUIDE));
        screen(|_| {
            let page = view! { <Handed handout=handout /> }.to_html();
            assert!(page.contains("secret") && page.contains("999999999999"));
        });
    }
}
