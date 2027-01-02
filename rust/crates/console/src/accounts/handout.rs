//! What the owner of an AWS account needs to let this server in.

use leptos::prelude::*;
use serde::Deserialize;
use tenkacloud_ui::browser;
use tenkacloud_ui::cloudscape::svg;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{Button, Cell, Copy, External, Row, Table};

use crate::state::use_console;

const GUIDE: &str =
    "https://github.com/susumutomita/TenkaCloud/blob/main/infrastructure/templates/README.md";
/// The template comes with this page, so that it always fits the server and a browser saves it.
const TEMPLATE: &str =
    include_str!("../../../../../infrastructure/templates/competitor-bootstrap.yaml");
const FILE: &str = "competitor-bootstrap.yaml";
/// Any name does. One that is given needs no thought.
const STACK: &str = "tenkacloud-competitor";

/// The role that this server enters an account with, unless somebody gave it another name.
pub const ROLE: &str = tenkacloud_core::organizer::COMPETITOR_ROLE;

/// Addresses of this server that open AWS with everything filled in.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Links {
    /// For the account that somebody is signed in to.
    account: String,
    /// For all accounts that are not connected yet, from the one that manages them.
    organization: String,
    /// How long they work.
    days: u32,
}

/// The parameters of the template, and the links that fill them in.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handout {
    /// The account of this server.
    #[serde(rename = "tenkaCloudAccountId")]
    operator: String,
    #[serde(rename = "competitorRoleName")]
    role: String,
    /// Missing where nobody has to prepare anything.
    external_id: Option<String>,
    /// Missing where AWS cannot read a template from this server.
    setup: Option<Links>,
}

impl Handout {
    /// Nothing, where nobody has to prepare anything.
    pub fn needed(self) -> Option<Self> {
        self.external_id.is_some().then_some(self)
    }

    /// Opens AWS for one account.
    pub fn for_one(&self) -> Option<String> {
        let links = self.setup.as_ref()?;
        Some(format!("{}{}", browser::origin(), links.account))
    }

    /// Opens AWS for all accounts of an organization.
    pub fn for_all(&self) -> Option<String> {
        let links = self.setup.as_ref()?;
        Some(format!("{}{}", browser::origin(), links.organization))
    }

    fn values(&self) -> [(&'static str, String); 3] {
        [
            ("TenkaCloudAccountId", self.operator.clone()),
            ("ExternalId", self.external_id.clone().unwrap_or_default()),
            ("RoleName", self.role.clone()),
        ]
    }

    /// Everything in one message to whoever owns an account.
    pub fn message(&self, t: T) -> String {
        if let (Some(link), Some(links)) = (self.for_one(), &self.setup) {
            let about = [("link", link), ("days", links.days.to_string())];
            return t.fill("competitor_accounts.message_link", about);
        }
        let values = self
            .values()
            .map(|(name, value)| format!("{name}: {value}"));
        let about = [
            ("file", FILE.to_owned()),
            ("stack", STACK.to_owned()),
            ("values", values.join("\n")),
        ];
        t.fill("competitor_accounts.message_by_hand", about)
    }
}

/// Where the ways to prepare accounts are explained in full.
#[component]
pub fn Guide() -> impl IntoView {
    let t = use_t();
    view! { <External to=GUIDE>{t.at("competitor_accounts.bootstrap_guide_link")}</External> }
}

/// How to create the role without a link.
#[component]
pub fn ByHand(handout: Handout) -> impl IntoView {
    let t = use_t();
    let region = use_console().config().region.unwrap_or_default();
    let console =
        format!("https://{region}.console.aws.amazon.com/cloudformation/home?region={region}");
    let save = move |()| browser::download(FILE, "application/yaml", TEMPLATE);
    let mut values = vec![(
        t.text("competitor_accounts.by_hand_stack"),
        STACK.to_owned(),
    )];
    values.extend(
        handout
            .values()
            .map(|(name, value)| (name.to_owned(), value)),
    );
    let values = StoredValue::new(values);
    // With a setup link this table was previously hidden until the owner chose manual setup.
    let linked = handout.setup.is_some();
    let row = move |(name, value): (String, String)| {
        let text = value.clone();
        let shown = if linked && name == "ExternalId" {
            let visible = RwSignal::new(false);
            view! {
                <code>{move || if visible.get(){text.clone()} else {"••••••••".to_owned()} }</code>
                <Button press=move |()| visible.update(|v| *v = !*v)>
                    {move || t.text(if visible.get(){"competitor_accounts.hide_value"}else{"competitor_accounts.show_value"})}
                </Button>
            }.into_any()
        } else {
            view! { <code>{text}</code> }.into_any()
        };
        view! {
            <Row>
                <Cell>{name}</Cell>
                <Cell>
                    {shown}
                </Cell>
                <Cell>
                    <Copy text=Signal::stored(value) />
                </Cell>
            </Row>
        }
    };
    let heads = [
        "competitor_accounts.by_hand_name",
        "competitor_accounts.by_hand_value",
        "competitor_accounts.by_hand_copy",
    ];
    view! {
        <ol class="steps">
            <li>
                <div class="stack xs">
                    <p>{t.at("competitor_accounts.by_hand_template")}</p>
                    <div>
                        <Button icon=svg::DOWNLOAD press=save>
                            {FILE}
                        </Button>
                    </div>
                </div>
            </li>
            <li>
                <div class="stack xs">
                    <p>{t.at("competitor_accounts.by_hand_upload")}</p>
                    <External to=console>{t.at("competitor_accounts.by_hand_open")}</External>
                </div>
            </li>
            <li>
                <div class="stack xs">
                    <p>{t.at("competitor_accounts.by_hand_enter")}</p>
                    <Table
                        heads=heads.map(|key| t.text(key)).to_vec()
                        rows=move || values.get_value().into_iter().map(row).collect_view()
                    />
                </div>
            </li>
            <li>
                <p>{t.at("competitor_accounts.by_hand_create")}</p>
            </li>
        </ol>
    }
}

#[cfg(test)]
pub mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{screen, with};

    pub fn handout(added: Value) -> Handout {
        let handout = json!({
            "tenkaCloudAccountId": "999999999999", "competitorRoleName": ROLE,
            "externalId": "secret",
        });
        serde_json::from_value(with(handout, added)).expect("a handout")
    }

    pub fn links() -> Value {
        json!({ "setup": { "account": "/setup/one", "organization": "/setup/all", "days": 30 } })
    }

    #[test]
    fn whoever_owns_an_account_gets_everything_in_one_message() {
        // A Simulator needs none of it.
        assert_eq!(handout(json!({ "externalId": null })).needed(), None);
        screen(|shown| {
            let linked = handout(links()).message(shown.t);
            assert!(linked.contains("/setup/one") && linked.contains("30"));
            // Whoever has the link needs no value.
            assert!(!linked.contains("secret"));
            let by_hand = handout(json!({})).message(shown.t);
            let all =
                format!("TenkaCloudAccountId: 999999999999\nExternalId: secret\nRoleName: {ROLE}");
            assert!(by_hand.contains(&all) && by_hand.contains(FILE) && by_hand.contains(STACK));
        });
    }

    #[test]
    fn nothing_has_to_be_made_up_by_hand() {
        screen(|_| {
            let page = view! { <ByHand handout=handout(json!({})) /> }.to_html();
            for value in ["999999999999", "secret", ROLE, STACK, FILE] {
                assert!(page.contains(value), "{value}");
            }
            // It is saved, not opened in another tab.
            assert!(!page.contains("raw.githubusercontent.com"));
            assert!(TEMPLATE.contains(ROLE) && TEMPLATE.contains("ExternalId"));
        });
    }
}
