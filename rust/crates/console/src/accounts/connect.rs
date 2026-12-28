//! Connecting one more account or team.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Choice, Field, Foot, Kind, Line, More, Notice, Pairs, Radios, Tone,
};

use super::credentials::Credentials;
use super::handout::{Handout, ROLE};
use super::setup::Guided;
use super::{Cloud, PATH, Prepared, is_account};
use crate::state::use_console;

const LONGEST_ALIAS: usize = 120;

fn name(t: T, cloud: &str) -> String {
    match cloud {
        "aws" => "AWS".into(),
        "gcp" => "Google Cloud".into(),
        "azure" => "Azure".into(),
        _ => t.text("cloud_connections.sakura"),
    }
}

/// What the server registers. It knows the region itself.
fn body(cloud: &Cloud, chosen: &str, account: &str, role: &str, alias: &str) -> Option<Value> {
    let prepared = |it: &Prepared| {
        json!({
            "awsAccountId": it.aws_account_id, "region": it.region,
            "competitorRoleName": it.bootstrap_role_name,
        })
    };
    let mut body = match cloud {
        Cloud::Aws => json!({ "awsAccountId": account, "competitorRoleName": role }),
        Cloud::Simulator(simulator) => prepared(simulator),
        Cloud::Simulators(running) => {
            let one = running.iter().find(|one| one.binding.name() == chosen)?;
            let mut body = prepared(&one.prepared);
            body["simulatorAuthority"] = json!(one.binding);
            body
        }
    };
    if !alias.is_empty() {
        body["alias"] = json!(alias);
    }
    let account = body["awsAccountId"].as_str().is_some_and(is_account);
    (account && alias.chars().count() <= LONGEST_ALIAS).then_some(body)
}

/// What it means to play in the account that TenkaCloud itself runs in.
#[component]
pub fn HostingAccount() -> impl IntoView {
    let t = use_t();
    view! {
        <Notice tone=Tone::Warning title=t.at("competitor_accounts.hosting_header")>
            {t.at("competitor_accounts.hosting_risk")}
        </Notice>
    }
}

/// What everybody has to know about a Simulator that this server started.
#[component]
pub fn AboutSimulator(simulator: Prepared) -> impl IntoView {
    let t = use_t();
    let endpoint = simulator.endpoint;
    view! {
        <Notice title=t.at("competitor_accounts.simulator_header")>
            <div class="stack xs">
                <p>{t.at("competitor_accounts.simulator_body")}</p>
                {endpoint.map(|endpoint| view! { <p>"AWS_ENDPOINT_URL: " {endpoint}</p> })}
                <p>
                    {t.at("competitor_accounts.add_modal_account_id_label")} ": "
                    {simulator.aws_account_id}
                </p>
                <p>
                    {t.at("competitor_accounts.add_modal_role_label")} ": "
                    {simulator.bootstrap_role_name}
                </p>
                <p>{t.at("competitor_accounts.simulator_verify")}</p>
            </div>
        </Notice>
    }
}

#[component]
fn AwsForm(
    cloud: Cloud,
    busy: RwSignal<bool>,
    close: Callback<()>,
    /// Goes back to the choice of a cloud, where there is one.
    back: Option<Callback<()>>,
    added: Callback<Option<Guided>>,
) -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let text = |text: &str| RwSignal::new(text.to_owned());
    let (chosen, account, role, alias) = (text(""), text(""), text(ROLE), text(""));
    let failed = RwSignal::new(None::<String>);
    // The account that TenkaCloud itself runs in, once the server said that it is this one.
    let hosting = RwSignal::new(None::<String>);
    let is_hosting = Memo::new(move |_| {
        account.with(|account| hosting.with(|hosting| hosting.as_deref() == Some(account.trim())))
    });
    let kept = StoredValue::new(cloud.clone());
    let body = Memo::new(move |_| {
        let (chosen, account, role, alias) = (chosen.get(), account.get(), role.get(), alias.get());
        kept.with_value(|cloud| body(cloud, &chosen, account.trim(), role.trim(), &alias))
    });
    let off = move || body.with(Option::is_none) || !console.is_owner();
    let send = move |()| {
        let Some(mut body) = body.get_untracked() else {
            return;
        };
        if is_hosting.get_untracked() {
            body["hostingAccount"] = json!(true);
        }
        let asked = account.with_untracked(|account| account.trim().to_owned());
        busy.set(true);
        failed.set(None);
        spawn_local(async move {
            let call = Call::post(PATH).json(body);
            let made = console.send::<Handout>(call).await;
            busy.try_set(false);
            match made {
                Ok(made) => added.run(made.needed().map(|handout| Guided {
                    keys: vec![asked],
                    handout,
                })),
                Err(failure) if failure.reason() == Some("hosting_account") => {
                    drop(hosting.try_set(Some(asked)));
                }
                Err(failure) => drop(failed.try_set(Some(failure.to_string()))),
            }
        });
    };
    let account_wrong = move || {
        let is_wrong = account.with(|id| !id.trim().is_empty() && !is_account(id.trim()));
        is_wrong.then(|| t.text("competitor_accounts.add_modal_account_id_invalid"))
    };
    let region = move |region: String| {
        let region = view! { <code>{region}</code> }.into_any();
        vec![(t.text("competitor_accounts.add_modal_region_label"), region)]
    };
    let named = move || {
        view! {
            <Field
                label=t.at("competitor_accounts.add_modal_alias_label")
                about=t.at("competitor_accounts.add_modal_alias_description")
            >
                <Line
                    text=alias
                    off=busy
                    example=Signal::stored("Team Acme prod".to_owned())
                    wrong=Signal::derive(move || {
                        alias.with(|alias| alias.chars().count() > LONGEST_ALIAS)
                    })
                />
            </Field>
        }
    };
    let is_aws = cloud == Cloud::Aws;
    let fields = match cloud {
        Cloud::Aws => view! {
            <Field
                label=t.at("competitor_accounts.add_modal_account_id_label")
                about=t.at("competitor_accounts.add_modal_account_id_description")
                wrong=Signal::derive(account_wrong)
            >
                <Line text=account off=busy example=Signal::stored("123456789012".to_owned()) />
            </Field>
            // Nobody has to know any of this. What is there already works.
            <More title=t.at("competitor_accounts.add_modal_more")>
                {named()}
                <Field
                    label=t.at("competitor_accounts.add_modal_role_label")
                    about=t.at("competitor_accounts.add_modal_role_description")
                >
                    <Line text=role off=busy />
                </Field>
                <Pairs items=region(console.config().region.unwrap_or_default()) />
            </More>
        }
        .into_any(),
        Cloud::Simulator(simulator) => view! {
            <AboutSimulator simulator=simulator />
            {named()}
        }
        .into_any(),
        Cloud::Simulators(running) => {
            let option = |name: String| (name.clone(), name);
            let options: Vec<_> = running
                .iter()
                .map(|one| option(one.binding.name()))
                .collect();
            view! {
                <Field label=Signal::stored("Simulator".to_owned())>
                    <Choice
                        options=Signal::stored(options)
                        chosen=chosen
                        choose=move |name| chosen.set(name)
                        empty=Signal::stored("—".to_owned())
                        off=busy
                    />
                </Field>
                {named()}
            }
            .into_any()
        }
    };
    view! {
        {move || failed.get().map(|why| view! { <Notice tone=Tone::Bad>{why}</Notice> })}
        {move || is_hosting.get().then(|| view! { <HostingAccount /> })}
        {fields}
        <Foot>
            {back
                .map(|back| {
                    view! {
                        <Button off=busy press=back>
                            {t.at("cloud_connections.back")}
                        </Button>
                    }
                })}
            <Button off=busy press=close>
                {t.at("competitor_accounts.add_modal_cancel")}
            </Button>
            <Button kind=Kind::Primary off=Signal::derive(off) busy=busy press=send>
                {move || {
                    t.text(
                        match (is_hosting.get(), is_aws) {
                            (true, _) => "competitor_accounts.hosting_submit",
                            (false, true) => "competitor_accounts.add_modal_next",
                            (false, false) => "competitor_accounts.add_modal_submit",
                        },
                    )
                }}
            </Button>
        </Foot>
    }
}

/// First which cloud, then what that one needs.
#[component]
pub fn Connect(
    cloud: Cloud,
    busy: RwSignal<bool>,
    close: Callback<()>,
    /// Goes on with what the owner of the account has to do, if anything.
    added: Callback<Option<Guided>>,
) -> impl IntoView {
    let t = use_t();
    let others = use_console().config().other_clouds;
    // There is nothing to choose between.
    if cloud != Cloud::Aws || !others {
        return view! { <AwsForm cloud=cloud busy=busy close=close back=None added=added /> }
            .into_any();
    }
    let chosen = RwSignal::new(String::new());
    let goes_on = RwSignal::new(false);
    let options = move || {
        let about = |cloud| match cloud {
            "aws" => "cloud_connections.aws_method",
            _ => "cloud_connections.registration_only",
        };
        let clouds = ["aws", "gcp", "azure", "sakura"];
        let option = |cloud: &'static str| (cloud.to_owned(), name(t, cloud), t.text(about(cloud)));
        clouds.map(option).to_vec()
    };
    let back = Callback::new(move |()| goes_on.set(false));
    let choice = move || {
        view! {
            <Field
                label=t.at("cloud_connections.provider")
                about=t.at("cloud_connections.choose_description")
                group=true
            >
                <Radios
                    name="cloud"
                    options=Signal::derive(options)
                    chosen=chosen
                    choose=move |cloud| chosen.set(cloud)
                />
            </Field>
            <Foot>
                <Button press=close>{t.at("competitor_accounts.add_modal_cancel")}</Button>
                <Button
                    kind=Kind::Primary
                    off=Signal::derive(move || chosen.with(String::is_empty))
                    press=move |()| goes_on.set(true)
                >
                    {t.at("cloud_connections.continue")}
                </Button>
            </Foot>
        }
    };
    let form = move || {
        let chosen = chosen.get_untracked();
        let title = name(t, &chosen);
        let other = match &*chosen {
            "gcp" => "gcp",
            "azure" => "azure",
            "sakura" => "sakura",
            _ => {
                return view! {
                    <h3>{title}</h3>
                    <AwsForm
                        cloud=Cloud::Aws
                        busy=busy
                        close=close
                        back=Some(back)
                        added=added
                    />
                }
                .into_any();
            }
        };
        view! {
            <h3>{title}</h3>
            <Credentials cloud=other busy=busy />
            <Foot>
                <Button off=busy press=back>
                    {t.at("cloud_connections.back")}
                </Button>
                <Button off=busy press=close>
                    {t.at("competitor_accounts.bulk_modal_close")}
                </Button>
            </Foot>
        }
        .into_any()
    };
    (move || match goes_on.get() {
        true => form(),
        false => choice().into_any(),
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Accounts;
    use crate::testing::{screen, screen_of};

    fn simulators() -> Cloud {
        let running = json!({ "items": [], "authorities": [{
            "authorityId": "a", "generation": 2, "region": "us-east-1",
            "awsAccountId": "000000000000", "bootstrapRoleName": "Prepared",
        }] });
        serde_json::from_value::<Accounts>(running)
            .expect("accounts")
            .cloud()
    }

    #[test]
    fn sends_what_the_server_needs() {
        let aws = |account, alias| body(&Cloud::Aws, "", account, ROLE, alias);
        assert_eq!(aws("12", ""), None);
        let long = "x".repeat(121);
        assert_eq!(aws("123456789012", &long), None);
        let expected = json!({
            "awsAccountId": "123456789012", "competitorRoleName": ROLE, "alias": "Red",
        });
        assert_eq!(aws("123456789012", "Red"), Some(expected));
        // One of the running Simulators has to be chosen.
        assert_eq!(body(&simulators(), "", "", ROLE, ""), None);
        let expected = json!({
            "awsAccountId": "000000000000", "region": "us-east-1", "competitorRoleName": "Prepared",
            "simulatorAuthority": { "authorityId": "a", "generation": 2 },
        });
        assert_eq!(body(&simulators(), "a / 2", "", ROLE, ""), Some(expected));
    }

    #[test]
    fn offers_the_clouds_that_the_server_offers() {
        let page = |cloud: Cloud| {
            let (busy, nothing) = (RwSignal::new(false), Callback::new(|_| ()));
            view! {
                <Connect cloud=cloud busy=busy close=Callback::new(|()| ()) added=nothing />
            }
            .to_html()
        };
        screen(|_| {
            // Where there is only AWS, the first question is the account.
            let page = page(Cloud::Aws);
            assert!(!page.contains("Azure") && page.contains("AWS Account ID"));
            // The rest is there for whoever looks for it.
            let more = page.find("詳細設定").expect("more settings");
            assert!(page.find("IAM Role 名").is_some_and(|role| role > more));
        });
        screen_of(
            |config| config.other_clouds = true,
            |_| {
                assert!(page(Cloud::Aws).contains("Azure"));
                let page = page(simulators());
                assert!(page.contains(">—<") && !page.contains("Azure"));
            },
        );
    }
}
