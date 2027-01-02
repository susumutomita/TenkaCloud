//! From an account that is registered to one that this server gets into.

use leptos::prelude::*;
use leptos::task::spawn_local;
use tenkacloud_ui::browser;
use tenkacloud_ui::i18n::use_t;
use tenkacloud_ui::parts::{
    Button, Copy, External, Foot, Kind, Notice, Panel, Radios, Status, Tone,
};
use tenkacloud_ui::router::use_router;
use tenkacloud_ui::time;

use super::handout::{ByHand, Guide, Handout};
use super::{Account, Accounts, is_refused};
use crate::source::Source;

/// How long after an answer AWS is asked again, and how often before somebody has to press.
const AGAIN: i64 = 10_000;
const TIMES: u32 = 60;

const ORGANIZATIONS: &str = "https://console.aws.amazon.com/organizations/v2/home/accounts";

/// The accounts that somebody sets up now, and what they need.
#[derive(Clone, Debug, PartialEq)]
pub struct Guided {
    /// What tells these accounts from every other one.
    pub keys: Vec<String>,
    pub handout: Handout,
}

/// Tries the accounts again and again until all of them let this server in.
#[derive(Clone, Copy)]
struct Watch {
    source: Source<Accounts>,
    keys: StoredValue<Vec<String>>,
    asking: RwSignal<bool>,
    /// It was asked so often that somebody has to look.
    tired: RwSignal<bool>,
    failed: RwSignal<Option<String>>,
    /// When the last round ended, and how many there were.
    rounds: StoredValue<(i64, u32)>,
}

impl Watch {
    fn new(source: Source<Accounts>, keys: Vec<String>) -> Self {
        Self {
            source,
            keys: StoredValue::new(keys),
            asking: RwSignal::new(false),
            tired: RwSignal::new(false),
            failed: RwSignal::new(None),
            rounds: StoredValue::new((0, 0)),
        }
    }

    fn accounts(self) -> Vec<Account> {
        let is_ours =
            |account: &&Account| self.keys.with_value(|keys| keys.contains(&account.key()));
        self.source.value.with(|all| {
            let all = all.iter().flat_map(|all| &all.items);
            all.filter(is_ours).cloned().collect()
        })
    }

    fn round(self) {
        if self.asking.get_untracked() {
            return;
        }
        self.asking.set(true);
        let left = untrack(|| self.accounts()).into_iter();
        let left: Vec<_> = left.filter(|account| !account.verified).collect();
        let console = self.source.console;
        spawn_local(async move {
            let mut failed = None;
            let mut is_news = false;
            for account in left {
                match console.tell(account.verify()).await {
                    Ok(()) => is_news = true,
                    // Nobody created the role yet.
                    Err(failure) if is_refused(&failure) => {}
                    Err(failure) => failed = Some(failure.to_string()),
                }
            }
            if is_news {
                self.source.renew().await;
            }
            let _ = self.failed.try_set(failed);
            let done = |rounds: &mut (i64, u32)| {
                *rounds = (time::now(), rounds.1 + 1);
                rounds.1 >= TIMES
            };
            if self.rounds.try_update_value(done) == Some(true) {
                let _ = self.tired.try_set(true);
            }
            let _ = self.asking.try_set(false);
        });
    }

    /// Whether it is time for another round. Nobody waits for one while another page is in front.
    fn is_due(self) -> bool {
        let (last, _) = self.rounds.get_value();
        !self.tired.get_untracked() && browser::is_seen() && time::now() - last >= AGAIN
    }

    fn start(self) {
        Effect::new(move || {
            browser::every(1000, move || {
                if self.is_due() {
                    self.round();
                }
            });
        });
    }

    fn again(self) {
        self.rounds.set_value((0, 0));
        self.tired.set(false);
        self.round();
    }
}

/// How many of the accounts are connected by now.
#[component]
fn Waiting(watch: Watch, done: Memo<usize>, all: usize) -> impl IntoView {
    let t = use_t();
    let counts = move || [("done", done.get().to_string()), ("total", all.to_string())];
    let state = move || {
        if done.get() == all {
            let text = match all {
                1 => t.text("competitor_accounts.setup_connected"),
                _ => t.fill("competitor_accounts.setup_connected_all", counts()),
            };
            return view! { <Status tone=Tone::Good>{text}</Status> }.into_any();
        }
        if watch.tired.get() {
            return view! {
                <Status tone=Tone::Warning>
                    {t.text("competitor_accounts.setup_tired")}
                </Status>
                <div>
                    <Button press=move |()| watch.again()>
                        {t.at("competitor_accounts.setup_again")}
                    </Button>
                </div>
            }
            .into_any();
        }
        let text = match all {
            1 => t.text("competitor_accounts.setup_waiting"),
            _ => t.fill("competitor_accounts.setup_waiting_many", counts()),
        };
        view! { <Status moving=true>{text}</Status> }.into_any()
    };
    let failed = move || {
        let failed = watch.failed.get()?;
        Some(view! { <Notice tone=Tone::Bad>{failed}</Notice> })
    };
    view! {
        <div class="stack xs" role="status">
            {state}
            {failed}
        </div>
    }
}

/// One thing to do: what, and below it how.
fn step(what: impl IntoView + 'static, how: impl IntoView + 'static) -> impl IntoView {
    view! {
        <li>
            <div class="stack xs">
                <p class="strong">{what}</p>
                {how}
            </div>
        </li>
    }
}

/// Leads to the page of AWS, and waits until it did its work.
#[component]
pub fn Setup(source: Source<Accounts>, guided: Guided, close: Callback<()>) -> impl IntoView {
    let t = use_t();
    let router = use_router();
    let Guided { keys, handout } = guided;
    let all = keys.len();
    let first = keys.first().cloned().unwrap_or_default();
    let watch = Watch::new(source, keys);
    watch.start();
    let done = Memo::new(move |_| {
        let accounts = watch.accounts().into_iter();
        accounts.filter(|account| account.verified).count()
    });
    let is_done = Memo::new(move |_| done.get() == all);
    // TenkaCloud may run in the account that manages the others, where AWS creates nothing this way.
    let left_out = Memo::new(move |_| {
        let mut accounts = watch.accounts().into_iter();
        accounts.any(|account| account.hosting_account && !account.verified)
    });
    let about = move |key| view! { <p class="small">{t.at(key)}</p> };
    let waiting = move || {
        let state = view! { <Waiting watch=watch done=done all=all /> };
        step(t.at("competitor_accounts.setup_wait"), state)
    };
    let message = StoredValue::new(handout.message(t));
    let send = move |kind| {
        view! {
            <div>
                <Copy
                    text=Signal::stored(message.get_value())
                    label=t.at("competitor_accounts.setup_copy_message")
                    kind=kind
                />
            </div>
        }
    };
    let open = move |link: String| {
        view! {
            <div>
                <External to=link button=Kind::Primary>
                    {t.at("competitor_accounts.setup_open")}
                </External>
            </div>
        }
    };
    let kept = StoredValue::new(handout.clone());
    let one = {
        let first = first.clone();
        move |link: String| {
            let account = [("accountId", first.clone())];
            let sign_in = t.fill("competitor_accounts.setup_sign_in", account);
            view! {
                <ol class="steps">
                    {step(sign_in, about("competitor_accounts.setup_sign_in_about"))}
                    {step(
                        t.at("competitor_accounts.setup_create"),
                        view! {
                            {open(link)}
                            {about("competitor_accounts.setup_create_about")}
                        },
                    )} {waiting()}
                </ol>
                <Panel minor=true title=t.at("competitor_accounts.setup_other_owner")>
                    {about("competitor_accounts.setup_other_owner_about")}
                    {send(Kind::Normal)}
                </Panel>
            }
        }
    };
    let from_above = move |link: String| {
        view! {
            {move || {
                left_out
                    .get()
                    .then(|| {
                        view! {
                            <Notice tone=Tone::Warning>
                                {t.at("competitor_accounts.setup_hosting_left_out")}
                            </Notice>
                        }
                    })
            }}
            <ol class="steps">
                {step(
                    t.at("competitor_accounts.setup_manager"),
                    about("competitor_accounts.setup_manager_about"),
                )}
                {step(
                    t.at("competitor_accounts.setup_unit"),
                    view! {
                        {about("competitor_accounts.setup_unit_about")}
                        <div>
                            <External to=ORGANIZATIONS>
                                {t.at("competitor_accounts.setup_unit_open")}
                            </External>
                        </div>
                    },
                )}
                {step(
                    t.at("competitor_accounts.setup_create"),
                    view! {
                        {open(link)}
                        {about("competitor_accounts.setup_create_all_about")}
                    },
                )} {waiting()}
            </ol>
        }
    };
    let by_each = move || {
        view! {
            <ol class="steps">
                {step(
                    t.at("competitor_accounts.setup_send"),
                    view! {
                        {send(Kind::Primary)}
                        {about("competitor_accounts.setup_send_about")}
                    },
                )} {waiting()}
            </ol>
        }
    };
    let without_link = move || {
        view! {
            <ByHand handout=kept.get_value() />
            <Waiting watch=watch done=done all=all />
            {(all > 1)
                .then(|| {
                    view! {
                        <p>
                            <Guide />
                        </p>
                    }
                })}
            <Panel minor=true title=t.at("competitor_accounts.setup_other_owner")>
                {about("competitor_accounts.message_by_hand_about")}
                {send(Kind::Normal)}
            </Panel>
        }
    };
    let way = RwSignal::new("above".to_owned());
    let ways = move || {
        let way = |name: &str| {
            let text = |part: &str| t.text(&format!("competitor_accounts.setup_way_{name}{part}"));
            (name.to_owned(), text(""), text("_about"))
        };
        vec![way("above"), way("each")]
    };
    let steps = match (handout.for_one(), handout.for_all()) {
        (Some(link), _) if all == 1 => one(link).into_any(),
        (_, Some(link)) => {
            let link = StoredValue::new(link);
            view! {
                <Radios
                    name="way"
                    options=Signal::derive(ways)
                    chosen=way
                    choose=move |chosen| way.set(chosen)
                    tiles=true
                />
                {move || match way.with(|way| way == "above") {
                    true => from_above(link.get_value()).into_any(),
                    false => by_each().into_any(),
                }}
            }
            .into_any()
        }
        _ => without_link().into_any(),
    };
    let has_link = handout.for_one().is_some();
    let help = [
        "competitor_accounts.setup_help_state",
        "competitor_accounts.setup_help_account",
        "competitor_accounts.setup_help_exists",
        "competitor_accounts.setup_help_new",
    ];
    let help = help.map(|key| view! { <li>{t.at(key)}</li> });
    view! {
        {steps}
        <Panel minor=true title=t.at("competitor_accounts.setup_help")>
            <ul class="small">{help}</ul>
        </Panel>
        {has_link
            .then(|| {
                view! {
                    <Panel minor=true title=t.at("competitor_accounts.setup_by_hand")>
                        <ByHand handout=kept.get_value() />
                    </Panel>
                }
            })}
        <Foot>
            <Button press=close>{t.at("competitor_accounts.setup_close")}</Button>
            {move || {
                is_done
                    .get()
                    .then(|| {
                        view! {
                            <Button
                                kind=Kind::Primary
                                press=move |()| router.go("/events/new")
                            >
                                {t.at("competitor_accounts.setup_event")}
                            </Button>
                        }
                    })
            }}
        </Foot>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tenkacloud_ui::http::Call;

    use super::super::handout::tests::{handout, links};
    use super::*;
    use crate::testing::screen;

    fn page(keys: &[&str], verified: usize, added: Value) -> String {
        let mut page = String::new();
        screen(|shown| {
            let source = Source::<Accounts>::new(shown.console, None, || Call::get("x"));
            let items = keys.iter().enumerate().map(|(place, id)| {
                json!({
                    "awsAccountId": id, "region": "ap-northeast-1", "competitorRoleName": "R",
                    "verified": place < verified,
                })
            });
            let items: Vec<_> = items.collect();
            source
                .value
                .set(serde_json::from_value(json!({ "items": items })).ok());
            let guided = Guided {
                keys: keys.iter().map(|id| (*id).to_owned()).collect(),
                handout: handout(added),
            };
            let close = Callback::new(|()| ());
            page = view! { <Setup source=source guided=guided close=close /> }.to_html();
        });
        page
    }

    #[test]
    fn one_account_needs_one_press_in_aws() {
        let page = page(&["111111111111"], 0, links());
        assert!(page.contains("111111111111") && page.contains("href=\"/setup/one\""));
        assert!(page.contains("ExternalId") && !page.contains("secret"));
        assert!(!page.contains("aria-expanded"));
        assert!(!page.contains("/setup/all") && !page.contains("イベントを作成する"));
    }

    #[test]
    fn many_accounts_are_set_up_at_once() {
        let keys = ["111111111111", "222222222222", "333333333333"];
        let page = page(&keys, 1, links());
        assert!(page.contains("href=\"/setup/all\"") && page.contains("3 件中 1 件"));
        assert!(!page.contains("href=\"/setup/one\""));
    }

    #[test]
    fn goes_on_to_the_event_once_all_are_connected() {
        let page = page(&["111111111111"], 1, links());
        assert!(page.contains("接続できました") && page.contains("イベントを作成する"));
    }

    #[test]
    fn a_server_without_links_tells_what_to_enter() {
        let page = page(&["111111111111"], 0, json!({}));
        assert!(page.contains("secret") && page.contains("competitor-bootstrap.yaml"));
        assert!(!page.contains("/setup/"));
    }
}
