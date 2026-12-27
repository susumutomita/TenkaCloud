//! The screen with the accounts.

use leptos::prelude::*;
use tenkacloud_ui::http::Call;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Cell, Confirm, Dialog, Empty, Foot, Kind, Loading, More, Notice, Panel, Row, Status,
    Table, Title, Tone,
};

use super::bulk::Import;
use super::connect::{AboutSimulator, Connect};
use super::handout::{Guide, Handed, Handout};
use super::{Account, Accounts, Cloud, PATH};
use crate::source::Source;
use crate::state::use_console;

/// The accounts that are being tried, one after the other.
#[derive(Clone, Copy)]
struct Trying {
    source: Source<Accounts>,
    /// The key of the account whose own button was pressed.
    one: RwSignal<Option<String>>,
    /// How many of all the untried ones are done.
    all: RwSignal<Option<(usize, usize)>>,
}

impl Trying {
    fn one(self, account: &Account) {
        self.one.set(Some(account.key()));
        let work = self.source.console.tell(account.verify());
        self.source.attempt(async move {
            let made = work.await;
            self.one.try_set(None);
            made
        });
    }

    fn all(self) {
        let accounts = self.source.value.get_untracked();
        let accounts = accounts.into_iter().flat_map(|accounts| accounts.items);
        let untried: Vec<_> = accounts.filter(|account| !account.verified).collect();
        self.source.attempt(async move {
            let mut made = Ok(());
            for (done, account) in untried.iter().enumerate() {
                self.all.try_set(Some((done, untried.len())));
                // One failure does not stop the others. Each row tells its own state.
                if let Err(failure) = self.source.console.tell(account.verify()).await {
                    made = Err(failure);
                }
            }
            self.all.try_set(None);
            made
        });
    }
}

#[component]
fn Entry(account: Account, trying: Trying, ask: Callback<Account>) -> impl IntoView {
    let t = use_t();
    let kept = StoredValue::new(account.clone());
    let key = account.key();
    let busy = Signal::derive(move || trying.one.with(|one| one.as_ref() == Some(&key)));
    let console = trying.source.console;
    let off = Signal::derive(move || !console.is_owner() || trying.source.busy.get());
    let (status, verify) = match account.verified {
        true => ((Tone::Good, "Verified"), "competitor_accounts.verify_again"),
        false => ((Tone::Bad, "Unverified"), "competitor_accounts.verify"),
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
                <Status tone=status.0>{status.1}</Status>
            </Cell>
            <Cell>
                <div class="row">
                    <Button
                        off=off
                        busy=busy
                        press=move |()| kept.with_value(|account| trying.one(account))
                    >
                        {t.at(verify)}
                    </Button>
                    <Button kind=Kind::Plain off=off press=move |()| ask.run(kept.get_value())>
                        {t.at("competitor_accounts.delete")}
                    </Button>
                </div>
            </Cell>
        </Row>
    }
}

#[component]
fn List(source: Source<Accounts>, import: Callback<()>) -> impl IntoView {
    let t = use_t();
    let trying = Trying {
        source,
        one: RwSignal::new(None),
        all: RwSignal::new(None),
    };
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
    let about = move || match cloud.get()? {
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
        view! {
            <Button off=off busy=busy press=move |()| trying.all()>
                {label}
            </Button>
        }
    };
    // Nobody has to prepare the accounts of a Simulator.
    let is_aws = Memo::new(move |_| cloud.get() == Some(Cloud::Aws));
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
            return view! { <Empty title=t.text("competitor_accounts.table_empty") /> }.into_any();
        }
        let heads = [
            "competitor_accounts.add_modal_account_id_label",
            "competitor_accounts.col_alias",
            "competitor_accounts.add_modal_region_label",
            "competitor_accounts.col_role_name",
            "competitor_accounts.col_status",
            "competitor_accounts.col_actions",
        ];
        let row = move |account| view! { <Entry account=account trying=trying ask=ask /> };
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
    let handout = RwSignal::new(None::<Handout>);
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
        handout.set(given);
        renew();
    });
    let imported = Callback::new(move |()| renew());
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
                view! { <List source=source import=Callback::new(move |()| importing.set(true)) /> }
                    .into_any()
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
            <Import busy=busy close=close_import added=imported />
        </Dialog>
        <Dialog
            title=t.at("competitor_accounts.secret_modal_header")
            open=Signal::derive(move || handout.with(Option::is_some))
            close=move |()| handout.set(None)
            wide=true
        >
            {move || handout.get().map(|handout| view! { <Handed handout=handout /> })}
            <Foot>
                <Button kind=Kind::Primary press=move |()| handout.set(None)>
                    {t.at("competitor_accounts.secret_modal_close")}
                </Button>
            </Foot>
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
            let page = move || view! { <List source=source import=import /> }.to_html();
            let account = |id: &str, verified: bool| {
                json!({
                    "awsAccountId": id, "region": "ap-northeast-1", "competitorRoleName": "R",
                    "verified": verified,
                })
            };
            let answer = |more| serde_json::from_value(crate::testing::with(more, json!({}))).ok();
            source.value.set(answer(json!({ "items": [] })));
            let empty = page();
            assert!(empty.contains("AWSアカウントは未登録です") && empty.contains("Organizations"));
            assert!(!empty.contains("まとめて Verify"));
            let own = json!({ "hostingAccount": true });
            let items = [
                crate::testing::with(account("111111111111", true), own),
                account("222222222222", false),
            ];
            source.value.set(answer(json!({ "items": items })));
            let some = page();
            assert!(some.contains("未検証 1 件") && some.contains("再 Verify"));
            assert_eq!(some.matches("TenkaCloud と同じアカウント").count(), 1);
            let simulator = json!({
                "endpoint": "http://127.0.0.1:4566", "awsAccountId": "000000000000",
                "bootstrapRoleName": "R", "region": "ap-northeast-1",
            });
            source
                .value
                .set(answer(json!({ "items": items, "simulator": simulator })));
            let local = page();
            assert!(local.contains("127.0.0.1:4566"));
        });
    }
}
