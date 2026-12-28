//! The screen with the accounts.

use leptos::prelude::*;
use tenkacloud_ui::http::{Call, Failure};
use tenkacloud_ui::i18n::{T, use_t};
use tenkacloud_ui::parts::{
    Button, Cell, Confirm, Dialog, Empty, Kind, Loading, More, Notice, Panel, Row, Status, Table,
    Title, Tone,
};

use super::bulk::Import;
use super::connect::{AboutSimulator, Connect};
use super::handout::{Guide, Handout};
use super::setup::{Guided, Setup};
use super::{Account, Accounts, Cloud, PATH, is_refused};
use crate::source::Source;
use crate::state::use_console;

/// Why the server does not get into `account`, and what helps.
fn why(t: T, account: &Account, failure: &Failure) -> String {
    if !is_refused(failure) {
        return failure.to_string();
    }
    let about = [
        ("accountId", account.aws_account_id.clone()),
        ("role", account.competitor_role_name.clone()),
    ];
    t.fill("competitor_accounts.role_refused", about)
}

/// The accounts that are being tried, one after the other.
#[derive(Clone, Copy)]
struct Trying {
    t: T,
    source: Source<Accounts>,
    /// The key of the account whose own button was pressed.
    one: RwSignal<Option<String>>,
    /// How many of all the untried ones are done.
    all: RwSignal<Option<(usize, usize)>>,
}

impl Trying {
    fn new(t: T, source: Source<Accounts>) -> Self {
        Self {
            t,
            source,
            one: RwSignal::new(None),
            all: RwSignal::new(None),
        }
    }

    fn one(self, account: Account) {
        self.one.set(Some(account.key()));
        self.source.attempt_or(async move {
            let made = self.source.console.tell(account.verify()).await;
            self.one.try_set(None);
            made.map_err(|failure| why(self.t, &account, &failure))
        });
    }

    fn all(self) {
        let accounts = self.source.value.get_untracked();
        let accounts = accounts.into_iter().flat_map(|accounts| accounts.items);
        let untried: Vec<_> = accounts.filter(|account| !account.verified).collect();
        self.source.attempt_or(async move {
            let (mut refused, mut made) = (Vec::new(), Ok(()));
            for (done, account) in untried.iter().enumerate() {
                self.all.try_set(Some((done, untried.len())));
                // One failure does not stop the others. Each row tells its own state.
                match self.source.console.tell(account.verify()).await {
                    Ok(()) => {}
                    Err(failure) if is_refused(&failure) => {
                        refused.push(why(self.t, account, &failure));
                    }
                    Err(failure) => made = Err(failure.to_string()),
                }
            }
            self.all.try_set(None);
            made?;
            match refused.len() {
                0 => Ok(()),
                1 => Err(refused.remove(0)),
                many => {
                    let count = [("count", many.to_string())];
                    Err(self.t.fill("competitor_accounts.roles_refused", count))
                }
            }
        });
    }
}

/// Those of `accounts` that one link connects: AWS accounts that nobody finished, with one role.
fn unfinished(accounts: &[Account]) -> Vec<Account> {
    let is_open = |account: &&Account| !account.verified && account.simulator_authority.is_none();
    let open: Vec<_> = accounts.iter().filter(is_open).collect();
    let role = open.first().map(|first| &first.competitor_role_name);
    let is_alike = |account: &&&Account| Some(&account.competitor_role_name) == role;
    open.iter().filter(is_alike).copied().cloned().collect()
}

#[component]
fn Entry(
    account: Account,
    trying: Trying,
    /// Where somebody can still prepare the account.
    go_on: Option<Callback<Vec<Account>>>,
    ask: Callback<Account>,
) -> impl IntoView {
    let t = use_t();
    let kept = StoredValue::new(account.clone());
    let key = account.key();
    let busy = Signal::derive(move || trying.one.with(|one| one.as_ref() == Some(&key)));
    let console = trying.source.console;
    let off = Signal::derive(move || !console.is_owner() || trying.source.busy.get());
    let (status, verify) = match account.verified {
        true => (
            (Tone::Good, "competitor_accounts.connected"),
            "competitor_accounts.verify_again",
        ),
        false => (
            (Tone::Warning, "competitor_accounts.not_connected"),
            "competitor_accounts.verify",
        ),
    };
    // Going on with the setup tries the account too.
    let go_on = go_on.filter(|_| !account.verified);
    let action = match go_on {
        Some(go_on) => view! {
            <Button off=off press=move |()| go_on.run(vec![kept.get_value()])>
                {t.at("competitor_accounts.go_on")}
            </Button>
        }
        .into_any(),
        None => view! {
            <Button off=off busy=busy press=move |()| trying.one(kept.get_value())>
                {t.at(verify)}
            </Button>
        }
        .into_any(),
    };
    let alias = account
        .alias
        .clone()
        .ok_or("competitor_accounts.alias_unset");
    let alias = match alias {
        Ok(alias) => alias.into_any(),
        Err(unset) => view! { <span class="faint">{t.text(unset)}</span> }.into_any(),
    };
    let id = format!("{}{}", account.aws_account_id, account.start());
    let hosting = account.hosting_account.then(|| {
        view! { <div class="faint small">{t.text("competitor_accounts.hosting_label")}</div> }
    });
    view! {
        <Row>
            <Cell>
                <code>{id}</code>
                {hosting}
            </Cell>
            <Cell>{alias}</Cell>
            <Cell>
                <code>{account.region}</code>
            </Cell>
            <Cell>
                <code>{account.competitor_role_name}</code>
            </Cell>
            <Cell>
                <Status tone=status.0>{t.text(status.1)}</Status>
            </Cell>
            <Cell>
                <div class="row">
                    {action}
                    <Button kind=Kind::Plain off=off press=move |()| ask.run(kept.get_value())>
                        {t.at("competitor_accounts.delete")}
                    </Button>
                </div>
            </Cell>
        </Row>
    }
}

#[component]
fn List(
    source: Source<Accounts>,
    import: Callback<()>,
    go_on: Callback<Vec<Account>>,
) -> impl IntoView {
    let t = use_t();
    let trying = Trying::new(t, source);
    let asked = RwSignal::new(None::<Account>);
    let asking = RwSignal::new(false);
    let ask = Callback::new(move |account| {
        asked.set(Some(account));
        asking.set(true);
    });
    let accounts = Memo::new(move |_| source.value.get().map_or_else(Vec::new, |all| all.items));
    let cloud = Memo::new(move |_| source.value.with(|all| all.as_ref().map(Accounts::cloud)));
    let untried = Memo::new(move |_| {
        accounts.with(|accounts| accounts.iter().filter(|account| !account.verified).count())
    });
    let off = Signal::derive(move || !source.console.is_owner() || source.busy.get());
    let none = Memo::new(move |_| accounts.with(Vec::is_empty));
    let about = move || match cloud.get()? {
        Cloud::Aws if !none.get() => None,
        Cloud::Aws => Some(
            view! {
                <Notice title=t.at("competitor_accounts.host_bootstrap_header")>
                    <p>{t.at("competitor_accounts.host_bootstrap_info")}</p>
                    <p>
                        <Guide />
                    </p>
                </Notice>
            }
            .into_any(),
        ),
        Cloud::Simulator(simulator) => {
            Some(view! { <AboutSimulator simulator=simulator /> }.into_any())
        }
        Cloud::Simulators(running) => {
            let names: Vec<_> = running.iter().map(|one| one.binding.name()).collect();
            Some(view! { <Notice>"Simulator: " {names.join(", ")}</Notice> }.into_any())
        }
    };
    // Nobody has to prepare the accounts of a Simulator.
    let is_aws = Memo::new(move |_| cloud.get() == Some(Cloud::Aws));
    let open = Memo::new(move |_| accounts.with(|accounts| unfinished(accounts)));
    let actions = move || {
        let label = move || match trying.all.get() {
            Some((done, total)) => {
                let count = [("done", done.to_string()), ("total", total.to_string())];
                t.fill("competitor_accounts.verify_all_progress", count)
            }
            None => {
                let count = [("count", untried.get().to_string())];
                t.fill("competitor_accounts.verify_all", count)
            }
        };
        let busy = Signal::derive(move || trying.all.with(Option::is_some));
        let several = move || {
            let left = open.with(Vec::len);
            (is_aws.get() && left > 1).then(|| {
                let count = [("count", left.to_string())];
                view! {
                    <Button
                        kind=Kind::Primary
                        off=off
                        press=move |()| go_on.run(open.get_untracked())
                    >
                        {t.fill("competitor_accounts.go_on_all", count)}
                    </Button>
                }
            })
        };
        view! {
            <Button off=off busy=busy press=move |()| trying.all()>
                {label}
            </Button>
            {several}
        }
    };
    let count = Signal::derive(move || format!("({})", accounts.with(Vec::len)));
    let some = Memo::new(move |_| untried.get() > 0);
    let list = move |table: Callback<(), AnyView>| {
        if some.get() {
            view! {
                <Panel
                    title=t.at("cloud_connections.aws_accounts")
                    count=count
                    actions=actions
                    bare=true
                >
                    {move || table.run(())}
                </Panel>
            }
        } else {
            view! { <Panel bare=true>{move || table.run(())}</Panel> }
        }
    };
    let table = move || {
        let accounts = accounts.get();
        if accounts.is_empty() {
            let title = t.text("competitor_accounts.table_empty");
            let about = t.text("competitor_accounts.table_empty_about");
            return view! { <Empty title=title about=about /> }.into_any();
        }
        let heads = [
            "competitor_accounts.add_modal_account_id_label",
            "competitor_accounts.col_alias",
            "competitor_accounts.add_modal_region_label",
            "competitor_accounts.col_role_name",
            "competitor_accounts.col_status",
            "competitor_accounts.col_actions",
        ];
        let go_on = is_aws.get().then_some(go_on);
        let row =
            move |account| view! { <Entry account=account trying=trying go_on=go_on ask=ask /> };
        let rows = move || accounts.iter().cloned().map(row).collect_view();
        view! { <Table heads=heads.map(|key| t.text(key)).to_vec() rows=rows bare=true /> }
            .into_any()
    };
    let question = move || {
        let account = asked.with(|asked| {
            let name = |account: &Account| format!("{}{}", account.aws_account_id, account.start());
            asked.as_ref().map(name).unwrap_or_default()
        });
        t.fill(
            "competitor_accounts.delete_modal_body_1",
            [("accountId", account)],
        )
    };
    let remove = move |()| {
        asking.set(false);
        if let Some(account) = asked.get_untracked() {
            source.make(account.remove());
        }
    };
    view! {
        <More title=t.at("cloud_connections.aws_accounts") open=true>
            <div class="stack m">
                <div>
                    <Button
                        off=Signal::derive(move || off.get() || !is_aws.get())
                        press=import
                    >
                        {t.at("competitor_accounts.bulk_button")}
                    </Button>
                </div>
                {about}
                {move || list(Callback::new(move |()| table()))}
            </div>
        </More>
        <Confirm
            title=t.at("competitor_accounts.delete_modal_header")
            open=asking
            action=t.at("competitor_accounts.delete_modal_confirm")
            off=off
            act=remove
        >
            <p>{question}</p>
            <p>{t.at("competitor_accounts.host_delete_body")}</p>
        </Confirm>
    }
}

#[component]
pub fn AccountsPage() -> impl IntoView {
    let t = use_t();
    let console = use_console();
    let source = Source::<Accounts>::new(console, None, || Call::get(PATH));
    let known = Memo::new(move |_| source.value.with(Option::is_some));
    let (connecting, importing) = (RwSignal::new(false), RwSignal::new(false));
    // What a dialog is doing. It stays open until that is done.
    let busy = RwSignal::new(false);
    // The accounts that somebody connects now.
    let guided = RwSignal::new(None::<Guided>);
    let renew = move || leptos::task::spawn_local(source.renew());
    let close = move |open: RwSignal<bool>| {
        Callback::new(move |()| {
            if !busy.get_untracked() {
                open.set(false);
            }
        })
    };
    let (close_connect, close_import) = (close(connecting), close(importing));
    let added = Callback::new(move |given| {
        connecting.set(false);
        guided.set(given);
        renew();
    });
    let imported = Callback::new(move |()| renew());
    let prepare = Callback::new(move |given| {
        importing.set(false);
        guided.set(Some(given));
    });
    let go_on = Callback::new(move |accounts: Vec<Account>| {
        let Some(first) = accounts.first() else {
            return;
        };
        let call = Call::get(format!("{PATH}/setup")).query("role", &first.competitor_role_name);
        source.attempt(async move {
            let handout = console.send::<Handout>(call).await?;
            let keys = accounts.iter().map(Account::key).collect();
            let given = handout.needed().map(|handout| Guided { keys, handout });
            guided.try_set(given);
            Ok(())
        });
    });
    let cloud = move || {
        source
            .value
            .with_untracked(|all| all.as_ref().map(Accounts::cloud))
    };
    view! {
        <Title
            text=t.at("competitor_accounts.title")
            about=t.at("competitor_accounts.host_description")
        >
            <Button
                kind=Kind::Primary
                off=Signal::derive(move || !console.is_owner() || !known.get())
                press=move |()| connecting.set(true)
            >
                {t.at("competitor_accounts.add_button")}
            </Button>
        </Title>
        {source.trouble()}
        {move || match (known.get(), source.error()) {
            (true, _) => {
                let import = Callback::new(move |()| importing.set(true));
                view! { <List source=source import=import go_on=go_on /> }.into_any()
            }
            (false, None) => {
                view! { <Loading text=t.at("competitor_accounts.loading_spinner") /> }.into_any()
            }
            (false, Some(_)) => ().into_any(),
        }}
        <Dialog title=t.at("cloud_connections.add") open=connecting close=close_connect wide=true>
            {cloud()
                .map(|cloud| {
                    view! { <Connect cloud=cloud busy=busy close=close_connect added=added /> }
                })}
        </Dialog>
        <Dialog
            title=t.at("competitor_accounts.bulk_modal_header")
            open=importing
            close=close_import
            wide=true
        >
            <Import busy=busy close=close_import added=imported go_on=prepare />
        </Dialog>
        <Dialog
            title=t.at("competitor_accounts.secret_modal_header")
            open=Signal::derive(move || guided.with(Option::is_some))
            close=move |()| guided.set(None)
            wide=true
        >
            {move || {
                let guided_now = guided.get()?;
                let close = Callback::new(move |()| guided.set(None));
                Some(view! { <Setup source=source guided=guided_now close=close /> })
            }}
        </Dialog>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::screen;

    #[test]
    fn lists_the_accounts_and_what_is_left_to_do() {
        screen(|shown| {
            let source = Source::<Accounts>::new(shown.console, None, || Call::get(PATH));
            let import = Callback::new(|()| ());
            let go_on = Callback::new(|_| ());
            let page = move || view! { <List source=source import=import go_on=go_on /> }.to_html();
            let account = |id: &str, verified: bool| {
                json!({
                    "awsAccountId": id, "region": "ap-northeast-1", "competitorRoleName": "R",
                    "verified": verified,
                })
            };
            let answer = |more| serde_json::from_value(crate::testing::with(more, json!({}))).ok();
            source.value.set(answer(json!({ "items": [] })));
            let empty = page();
            assert!(empty.contains("接続済みの AWS アカウントはまだありません"));
            assert!(empty.contains("接続のしかた") && !empty.contains("まとめて確認"));
            let own = json!({ "hostingAccount": true });
            let items = [
                crate::testing::with(account("111111111111", true), own),
                account("222222222222", false),
            ];
            source.value.set(answer(json!({ "items": items })));
            let some = page();
            assert!(some.contains("未接続 1 件") && some.contains("もう一度確認"));
            assert_eq!(some.matches("設定を続ける").count(), 1);
            assert_eq!(some.matches("TenkaCloud と同じアカウント").count(), 1);
            let simulator = json!({
                "endpoint": "http://127.0.0.1:4566", "awsAccountId": "000000000000",
                "bootstrapRoleName": "R", "region": "ap-northeast-1",
            });
            source
                .value
                .set(answer(json!({ "items": items, "simulator": simulator })));
            let local = page();
            assert!(local.contains("127.0.0.1:4566") && !local.contains("設定を続ける"));
            let several = [
                account("222222222222", false),
                account("333333333333", false),
            ];
            source.value.set(answer(json!({ "items": several })));
            assert!(page().contains("2 件の設定を続ける"));
        });
    }

    #[test]
    fn a_closed_account_says_what_helps() {
        screen(|shown| {
            let account = json!({
                "awsAccountId": "111111111111", "region": "ap-northeast-1",
                "competitorRoleName": "Their-Role", "verified": false,
            });
            let account: Account = serde_json::from_value(account).expect("an account");
            let refused = |error: &str| {
                let body = json!({ "error": error, "message": "In English." });
                let text = body.to_string();
                why(
                    shown.t,
                    &account,
                    &Failure::Refused {
                        status: 422,
                        body,
                        text,
                    },
                )
            };
            let closed = refused("role_refused");
            assert!(closed.contains("111111111111") && closed.contains("Their-Role"));
            assert!(closed.contains("設定を続ける") && !closed.contains("In English."));
            assert!(refused("other").contains("In English."));
        });
    }

    #[test]
    fn one_link_connects_accounts_of_one_role() {
        let account = |id: &str, role: &str, verified: bool| {
            let account = json!({
                "awsAccountId": id, "region": "x", "competitorRoleName": role,
                "verified": verified,
            });
            serde_json::from_value::<Account>(account).expect("an account")
        };
        let all = [
            account("1", "R", true),
            account("2", "R", false),
            account("3", "Other", false),
            account("4", "R", false),
        ];
        let keys = |accounts: &[Account]| -> Vec<String> {
            unfinished(accounts).iter().map(Account::key).collect()
        };
        assert_eq!(keys(&all), ["2", "4"]);
        assert!(keys(&all[..1]).is_empty());
    }
}
