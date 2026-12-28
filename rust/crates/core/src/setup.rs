//! The links with which owners of AWS accounts create the role that lets this service in.
//!
//! A link names no account and holds no secret of its own. It is a promise of this organization that
//! whoever opens it gets the values for its role, as they would get them in a message.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::Sha256;

use crate::bail;
use crate::domain::HostingDomain;
use crate::engine::AccountConnection;
use crate::error::{Fault, Result, refuse_as};

/// Where a browser goes with the token of a link behind it.
pub const SETUP: &str = "/setup/";
/// Accounts are asked for weeks before an event.
const LASTS_MS: i64 = 30 * 24 * 60 * 60_000;
const PURPOSE: &[u8] = b"account setup v1:";
const MAC_BYTES: usize = 32;

/// Whose role a link creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Whose {
    /// The account that somebody is signed in to.
    Account,
    /// Every registered account that is not connected yet, from the management account of their
    /// organization in AWS.
    Organization,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Link {
    whose: Whose,
    role: String,
    until: i64,
}

fn over() -> Fault {
    refuse_as(
        410,
        "This link is over. Ask the organizers for another one.",
        "setup_expired",
    )
}

impl HostingDomain {
    fn setup_mac(&self, link: &[u8]) -> Result<Hmac<Sha256>> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.settings.master_key.as_bytes())
            .map_err(|error| Fault::internal(error.to_string()))?;
        mac.update(PURPOSE);
        mac.update(link);
        Ok(mac)
    }

    fn setup_link(&self, tenant: &str, whose: Whose, role: &str) -> Result<String> {
        let link = Link {
            whose,
            role: role.to_owned(),
            until: self.now() + LASTS_MS,
        };
        let link = serde_json::to_vec(&link)?;
        let mut token = self.setup_mac(&link)?.finalize().into_bytes().to_vec();
        token.extend(link);
        Ok(format!("{SETUP}{tenant}-{}", URL_SAFE_NO_PAD.encode(token)))
    }

    /// What the owner of an account needs to create `role`, for whoever may connect accounts. A
    /// Simulator needs none of it.
    pub(crate) fn handout(
        &self,
        cloud: &dyn AccountConnection,
        role: &str,
    ) -> Result<Map<String, Value>> {
        let mut handout = crate::object!({
            "tenkaCloudAccountId": cloud.operator_account_id(),
            "competitorRoleName": role,
        });
        if cloud.simulator().is_some() || cloud.authorities().is_some() {
            return Ok(handout);
        }
        handout.insert("externalId".into(), cloud.external_id().into());
        // Only an organization of a shared service can be found again from outside.
        if let Some(tenant) = self.settings.tenant.as_deref()
            && cloud.opens_setup()
        {
            let links = json!({
                "account": self.setup_link(tenant, Whose::Account, role)?,
                "organization": self.setup_link(tenant, Whose::Organization, role)?,
                "days": LASTS_MS / (24 * 60 * 60_000),
            });
            handout.insert("setup".into(), links);
        }
        Ok(handout)
    }

    /// Where the browser goes on from the link with `token`: to the page of AWS that creates the
    /// role, with everything filled in.
    pub async fn open_setup(&self, token: &str) -> Result<String> {
        let token = token.split_once('-').map(|(_, token)| token);
        let token = token.and_then(|token| URL_SAFE_NO_PAD.decode(token).ok());
        let Some((mac, link)) = token
            .as_deref()
            .and_then(|it| it.split_at_checked(MAC_BYTES))
        else {
            return Err(over());
        };
        self.setup_mac(link)?
            .verify_slice(mac)
            .map_err(|_| over())?;
        let link: Link = serde_json::from_slice(link)?;
        let cloud = self.settings.account_connection.as_ref();
        let cloud = cloud.filter(|cloud| cloud.opens_setup());
        let Some(cloud) = cloud.filter(|_| link.until > self.now()) else {
            return Err(over());
        };
        let accounts = match link.whose {
            Whose::Account => return cloud.setup(&link.role, None).await,
            // The account of this service may be the management account, where AWS creates nothing
            // this way.
            Whose::Organization => self.store.accounts()?.into_iter().filter(|account| {
                !account.verified
                    && !account.hosting_account
                    && account.simulator_authority.is_none()
                    && account.competitor_role_name == link.role
            }),
        };
        let accounts: Vec<_> = accounts.map(|account| account.aws_account_id).collect();
        if accounts.is_empty() {
            bail!(409, "setup_done" => "Every registered account is connected already.");
        }
        cloud.setup(&link.role, Some(&accounts)).await
    }
}
