//! Which Simulator or AWS account to use, and with whose credentials.

use std::rc::Rc;

use tenkacloud_core::cloud::normalize_simulator_endpoint;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::SimulatorAuthority;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::Transport;
use url::Url;

use crate::aws::{AwsApi, CredentialsProvider, Identity, OperatorSts};
use crate::bootstrap::SIMULATOR_ACCOUNT;
use crate::clouds::Operator;

#[cfg(not(target_arch = "wasm32"))]
use crate::local::private_input;
use crate::sigv4::Credentials;
use crate::validate;

/// Creates the operator's user in the operator's own account.
pub const OPERATOR_TEMPLATE: &str = include_str!("operator.yaml");
/// The user that the template creates, and how the name of a role in its place begins.
const OPERATOR: &str = "TenkaCloud-Operator";
pub(crate) const TOKEN_FORMAT: &str = "Simulator input must contain a valid local operator token (32-256 URL-safe characters, optionally followed by one newline in a file). Do not paste its contents into logs.";

/// Deliberately without `Debug`: it may carry the token itself.
#[derive(Clone, PartialEq, Eq)]
pub enum SimulatorToken {
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    Direct(String),
}

impl SimulatorToken {
    pub fn read(&self) -> Result<String> {
        let token = match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) => private_input::token(path)?,
            Self::Direct(token) => token.clone(),
        };
        if !validate::operator_token(&token) {
            fail!("{TOKEN_FORMAT}");
        }
        Ok(token)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SimulatorSettings {
    pub endpoint: String,
    pub token: SimulatorToken,
    pub region: String,
    /// Create or reuse this installation's own roles in the Simulator.
    pub bootstrap: bool,
    /// The participant cannot reach this in-page Simulator from an external CLI.
    pub browser_only: bool,
    /// An explicit binding, never inferred from a token, endpoint or account.
    pub authority: Option<SimulatorAuthority>,
}

impl SimulatorSettings {
    pub fn new(
        endpoint: &str,
        token: SimulatorToken,
        region: &str,
        bootstrap: bool,
    ) -> Result<Self> {
        if matches!(&token, SimulatorToken::Direct(token) if !validate::operator_token(token)) {
            fail!("{TOKEN_FORMAT}");
        }
        let endpoint = normalize_simulator_endpoint(endpoint)?;
        if !validate::region(region) {
            fail!("Simulator region must be a commercial AWS region identifier.");
        }
        Ok(Self {
            endpoint,
            token,
            region: region.to_owned(),
            bootstrap,
            browser_only: false,
            authority: None,
        })
    }

    /// Fails before catalog downloads or host state; connecting reads the token again.
    pub fn preflight(&self) -> Result<()> {
        self.token.read().map(drop)
    }
}

/// The operator's own AWS account, which the roles in competitor accounts trust. Its user or role
/// may do nothing but assume those roles. Deliberately without `Debug`.
#[derive(Clone)]
pub struct AmazonSettings {
    account_id: String,
    region: String,
    operator: Identity,
    /// Where the templates for the competitors' accounts are, if AWS can read them there.
    templates: Option<Url>,
}

impl AmazonSettings {
    /// With the lasting key of the operator's user.
    pub fn new(
        account_id: &str,
        region: &str,
        access_key_id: &str,
        secret_access_key: &str,
    ) -> Result<Self> {
        // Keys that begin otherwise belong to a session, which ends.
        if !access_key_id.starts_with("AKIA") || secret_access_key.is_empty() {
            fail!("Use the access key of the operator's own IAM user, not of a session.");
        }
        let operator = Identity::Fixed(Credentials {
            access_key_id: access_key_id.to_owned(),
            secret_access_key: secret_access_key.to_owned(),
            session_token: None,
            expiration: None,
        });
        Self::as_operator(account_id, region, operator)
    }

    /// With the credentials of a role, which `provider` issues whenever the last ones end.
    pub fn with_role(
        account_id: &str,
        region: &str,
        provider: CredentialsProvider,
    ) -> Result<Self> {
        Self::as_operator(account_id, region, Identity::session(provider))
    }

    fn as_operator(account_id: &str, region: &str, operator: Identity) -> Result<Self> {
        if !validate::account(account_id) || account_id == SIMULATOR_ACCOUNT {
            fail!("The operator's AWS account has a 12-digit ID.");
        }
        if !validate::region(region) {
            fail!("{region} is not a commercial AWS region.");
        }
        Ok(Self {
            account_id: account_id.to_owned(),
            region: region.to_owned(),
            operator,
            templates: None,
        })
    }

    /// The templates for the competitors' accounts are below `address` in a private bucket of
    /// Amazon S3, which the operator's user or role may read.
    pub fn with_templates(self, address: &str) -> Result<Self> {
        let templates = Url::parse(address).ok().filter(|url| {
            let amazon = url
                .host_str()
                .is_some_and(|host| host.ends_with(&format!(".s3.{}.amazonaws.com", self.region)));
            url.scheme() == "https" && amazon && url.path().ends_with('/') && url.query().is_none()
        });
        if templates.is_none() {
            fail!(
                "The templates are in a bucket of the same region, at https://<bucket>.s3.{}.amazonaws.com/<place>/.",
                self.region
            );
        }
        Ok(Self { templates, ..self })
    }

    pub fn region(&self) -> &str {
        &self.region
    }
    pub(crate) fn account_id(&self) -> &str {
        &self.account_id
    }
    pub(crate) fn templates(&self) -> Option<&Url> {
        self.templates.as_ref()
    }
    /// The operator, as whom roles are assumed.
    pub(crate) fn operator(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
    ) -> OperatorSts {
        OperatorSts {
            api: AwsApi {
                simulator: None,
                transport,
                platform,
            },
            region: self.region.clone(),
            operator: self.operator.clone(),
        }
    }

    /// The identity `name` that the same user vouches for, for a cloud that trusts it.
    pub fn identity(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
        name: String,
    ) -> Operator {
        Operator {
            sts: self.operator(transport, platform),
            account_id: self.account_id.clone(),
            name,
        }
    }

    /// Fails unless the credentials work, and belong to a user or role of the account that has no
    /// other purpose.
    pub async fn check(
        &self,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
    ) -> Result<()> {
        let caller = self.operator(transport, platform).caller().await?;
        if caller.account != self.account_id {
            fail!(
                "These credentials belong to the AWS account {}.",
                caller.account
            );
        }
        let user = format!("arn:aws:iam::{}:user/{OPERATOR}", self.account_id);
        let role = format!("arn:aws:sts::{}:assumed-role/{OPERATOR}", self.account_id);
        if caller.arn != user && !caller.arn.starts_with(&role) {
            fail!(
                "These credentials belong to {}. Use a key of {user}, or a role whose name begins with {OPERATOR}, which may only assume competitor roles.",
                caller.arn
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use async_trait::async_trait;
    use futures_util::future::LocalBoxFuture;
    use tenkacloud_https::message::{Request, Response};

    use super::*;

    const ACCOUNT: &str = "999999999999";

    /// A clock that stands still, in front of an STS that says as whom it was asked.
    struct Amazon {
        now: Cell<i64>,
        caller: RefCell<String>,
        asked: RefCell<Vec<String>>,
    }

    impl Platform for Amazon {
        fn now(&self) -> i64 {
            self.now.get()
        }
        fn random(&self, out: &mut [u8]) {
            out.fill(0);
        }
        fn log(&self, _message: &str) {}
        fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
        fn sleep(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(std::future::ready(()))
        }
        fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
            Box::pin(std::future::ready(false))
        }
    }

    #[async_trait(?Send)]
    impl Transport for Amazon {
        async fn send(&self, request: Request) -> Result<Response> {
            let body = String::from_utf8_lossy(&request.body).into_owned();
            let signed = request.header_value("authorization").unwrap_or_default();
            let key = signed.split(['=', '/']).nth(1).unwrap_or_default();
            self.asked.borrow_mut().push(format!("{key} {body}"));
            let answer = if body.contains("Action=GetCallerIdentity") {
                let caller = self.caller.borrow();
                format!(
                    "<GetCallerIdentityResponse><GetCallerIdentityResult><Account>{ACCOUNT}</Account><Arn>{caller}</Arn></GetCallerIdentityResult></GetCallerIdentityResponse>"
                )
            } else {
                "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>a</AccessKeyId><SecretAccessKey>s</SecretAccessKey><SessionToken>t</SessionToken></Credentials></AssumeRoleResult></AssumeRoleResponse>".to_owned()
            };
            Ok(Response::new(200, answer))
        }
        fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_role_takes_the_place_of_the_operators_user() -> Result<()> {
        let amazon = Rc::new(Amazon {
            now: Cell::new(0),
            caller: RefCell::default(),
            asked: RefCell::default(),
        });
        let issued = Rc::new(Cell::new(0));
        let (clock, count) = (Rc::clone(&amazon), Rc::clone(&issued));
        let provider: CredentialsProvider = Rc::new(move || {
            count.set(count.get() + 1);
            let credentials = Credentials {
                access_key_id: format!("ASIA{}", count.get()),
                secret_access_key: "secret".to_owned(),
                session_token: Some("token".to_owned()),
                expiration: Some(clock.now.get() + 3_600_000),
            };
            Box::pin(std::future::ready(Ok(credentials)))
        });
        let settings = AmazonSettings::with_role(ACCOUNT, "ap-northeast-1", provider)?;
        let parts = || (Rc::clone(&amazon) as Rc<_>, Rc::clone(&amazon) as Rc<_>);
        let check = async |caller: &str| {
            amazon.caller.replace(format!("arn:aws:{caller}"));
            let (transport, platform) = parts();
            settings.check(transport, platform).await
        };
        check("sts::999999999999:assumed-role/TenkaCloud-Operator/task").await?;
        let broad = check("sts::999999999999:assumed-role/Administrator/task").await;
        assert!(broad.is_err_and(|error| error.to_string().contains("may only assume")));
        assert!(check("iam::999999999999:root").await.is_err());
        // One session serves all of them until shortly before it ends.
        assert_eq!(issued.get(), 1);
        amazon.now.set(3_400_000);

        // AWS lets no role name an identity by itself, so another role without permissions does.
        let (transport, platform) = parts();
        let operator = settings.identity(transport, platform, "tc-of-acme".to_owned());
        let identity = "arn:aws:sts::999999999999:assumed-role/TenkaCloud-Identity/tc-of-acme";
        assert_eq!(operator.arn(), identity);
        operator.sts.vouch(ACCOUNT, "tc-of-acme").await?;
        let asked = amazon.asked.borrow().last().cloned().unwrap_or_default();
        assert!(asked.starts_with("ASIA2 Action=AssumeRole&"), "{asked}");
        for part in [
            "RoleArn=arn%3Aaws%3Aiam%3A%3A999999999999%3Arole%2FTenkaCloud-Identity",
            "RoleSessionName=tc-of-acme",
            "ExternalId=tc-of-acme",
        ] {
            assert!(asked.contains(part), "{asked}");
        }
        Ok(())
    }
}
