//! The clouds that teams play in.

mod bulk;
mod connect;
mod credentials;
mod handout;
mod page;
mod setup;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tenkacloud_ui::http::{Call, Failure};

pub use self::connect::HostingAccount;
pub use self::page::AccountsPage;
use crate::state::Console;

const PATH: &str = "admin/competitor-accounts";

/// How AWS names an account.
fn is_account(text: &str) -> bool {
    text.len() == 12 && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Which start of a Simulator an account belongs to. Another start does not know it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub authority_id: String,
    pub generation: u64,
}

impl Binding {
    fn name(&self) -> String {
        format!("{} / {}", self.authority_id, self.generation)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub simulator_authority: Option<Binding>,
    pub aws_account_id: String,
    pub region: String,
    pub competitor_role_name: String,
    pub alias: Option<String>,
    pub verified: bool,
    /// TenkaCloud itself runs in it too.
    #[serde(default)]
    pub hosting_account: bool,
}

/// Whether AWS did not let the server in, as long as nobody created the role as it has to be.
fn is_refused(failure: &Failure) -> bool {
    failure.reason() == Some("role_refused")
}

impl Account {
    /// What tells it from every other one.
    pub fn key(&self) -> String {
        match &self.simulator_authority {
            Some(Binding {
                authority_id,
                generation,
            }) => format!("sim:{authority_id}:{generation}:{}", self.aws_account_id),
            None => self.aws_account_id.clone(),
        }
    }

    /// Which start of which Simulator, if any.
    pub fn start(&self) -> String {
        let start = self.simulator_authority.as_ref();
        start.map_or_else(String::new, |start| format!(" — {}", start.name()))
    }

    pub fn name(&self) -> String {
        let alias = self.alias.as_deref().filter(|alias| !alias.is_empty());
        let alias = alias.map(|alias| format!(" ({alias})"));
        let (alias, start) = (alias.unwrap_or_default(), self.start());
        format!("{}{alias}{start}", self.aws_account_id)
    }

    fn bound(&self, call: Call) -> Call {
        match &self.simulator_authority {
            Some(start) => {
                let generation = start.generation.to_string();
                let call = call.query("authorityId", &start.authority_id);
                call.query("generation", &generation)
            }
            None => call,
        }
    }

    /// Lets the server try to enter the account.
    fn verify(&self) -> Call {
        let call = Call::post(format!("{PATH}/{}/verify", self.aws_account_id));
        self.bound(call.json(json!({})))
    }

    fn remove(&self) -> Call {
        self.bound(Call::delete(format!("{PATH}/{}", self.aws_account_id)))
    }
}

/// The one account that a Simulator has, prepared for this server already.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub aws_account_id: String,
    pub bootstrap_role_name: String,
    pub region: String,
    /// Only of a Simulator that this server started.
    endpoint: Option<String>,
}

/// One of several running Simulators.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Authority {
    #[serde(flatten)]
    pub binding: Binding,
    #[serde(flatten)]
    prepared: Prepared,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Accounts {
    authorities: Option<Vec<Authority>>,
    simulator: Option<Prepared>,
    pub items: Vec<Account>,
}

/// What the accounts belong to.
#[derive(Clone, Debug, PartialEq)]
enum Cloud {
    Aws,
    Simulator(Prepared),
    Simulators(Vec<Authority>),
}

impl Accounts {
    pub async fn ask(console: Console) -> Result<Self, Failure> {
        console.send(Call::get(PATH)).await
    }

    pub fn practice(&self) -> Option<String> {
        let simulator = self.simulator.as_ref()?;
        let id = &simulator.aws_account_id;
        self.usable()
            .into_iter()
            .find(|account| !account.hosting_account && account.aws_account_id == *id)
            .map(|account| account.aws_account_id)
    }

    fn cloud(&self) -> Cloud {
        match (&self.authorities, &self.simulator) {
            (Some(running), _) => Cloud::Simulators(running.clone()),
            (None, Some(simulator)) => Cloud::Simulator(simulator.clone()),
            (None, None) => Cloud::Aws,
        }
    }

    /// The accounts that teams can be put into now.
    pub fn usable(&self) -> Vec<Account> {
        let is_here = |account: &&Account| match (&self.authorities, &account.simulator_authority) {
            (Some(running), Some(start)) => running.iter().any(|each| each.binding == *start),
            (running, start) => running.is_none() && start.is_none(),
        };
        let usable = self.items.iter().filter(is_here);
        usable.filter(|account| account.verified).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn accounts(authorities: Value) -> Accounts {
        let account = |id: &str, verified: bool, start: Value| {
            json!({
                "awsAccountId": id, "region": "ap-northeast-1", "competitorRoleName": "R",
                "alias": "red", "verified": verified, "simulatorAuthority": start,
            })
        };
        let start = |generation: u64| json!({ "authorityId": "a", "generation": generation });
        let answer = json!({ "authorities": authorities, "items": [
            account("111111111111", true, Value::Null), account("222222222222", false, Value::Null),
            account("333333333333", true, start(1)), account("444444444444", true, start(2)),
        ] });
        serde_json::from_value(answer).expect("accounts")
    }

    #[test]
    fn offers_the_accounts_of_what_is_running() {
        let names = |accounts: Accounts| -> Vec<String> {
            accounts.usable().iter().map(Account::name).collect()
        };
        assert_eq!(names(accounts(Value::Null)), ["111111111111 (red)"]);
        let running = accounts(json!([{
            "authorityId": "a", "generation": 2, "region": "ap-northeast-1",
            "awsAccountId": "000000000000", "bootstrapRoleName": "R",
        }]));
        assert!(
            matches!(running.cloud(), Cloud::Simulators(all) if all[0].binding.generation == 2)
        );
        assert_eq!(running.usable()[0].key(), "sim:a:2:444444444444");
        assert_eq!(names(running), ["444444444444 (red) — a / 2"]);
    }

    #[test]
    fn asks_about_the_account_of_one_start() {
        let known = accounts(Value::Null);
        assert_eq!(known.cloud(), Cloud::Aws);
        let place = "admin/competitor-accounts/111111111111";
        assert_eq!(known.items[0].remove(), Call::delete(place));
        let bound = "admin/competitor-accounts/333333333333/verify?authorityId=a&generation=1";
        assert_eq!(known.items[2].verify(), Call::post(bound).json(json!({})));
    }
}
