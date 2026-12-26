//! The AWS role that a cloud platform gives to a running service, so that no lasting key of the
//! operator exists anywhere.

use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use serde_json::Value;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::parse_date;
use tenkacloud_https::message::{Request, Response, Transport, within};
use tenkacloud_https::sigv4::Credentials;
use url::{Url, form_urlencoded};

use crate::aws::{CredentialsProvider, assume_with_token};

const TIMEOUT_MS: u64 = 5_000;
const LIMIT: usize = 64 * 1024;
/// Where Amazon ECS tells a container the credentials of its task role.
const CONTAINERS: &str = "http://169.254.170.2";
/// Google Cloud's metadata server, which says who the running service is. By its address: a name
/// could be answered by somebody else.
const METADATA: &str =
    "http://169.254.169.254/computeMetadata/v1/instance/service-accounts/default/identity";

/// Asks one of the servers that only the process's own machine reaches.
async fn told(direct: &dyn Transport, request: Request) -> Result<Response> {
    let answer = within(direct, TIMEOUT_MS, direct.send(request)).await;
    let answer = answer.map_err(|error| {
        Fault::internal(format!("The platform did not say who runs this: {error}"))
    })?;
    if answer.status != 200 {
        fail!(
            "The platform did not say who runs this: HTTP {}.",
            answer.status
        );
    }
    Ok(answer)
}

fn address(text: &str) -> Result<Url> {
    Url::parse(text).map_err(|_| Fault::internal("The platform named no valid address."))
}

/// How this process becomes the operator's role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformRole {
    /// The task role of a container on Amazon ECS, whose credentials are at this path.
    Container(String),
    /// A role that trusts the Google service account which runs this container.
    Google { role_arn: String, region: String },
}

impl PlatformRole {
    async fn container(direct: &dyn Transport, path: &str) -> Result<Credentials> {
        let answer = told(
            direct,
            Request::get(address(&format!("{CONTAINERS}{path}"))?),
        );
        let answer = answer.await?.json(LIMIT).await?;
        let part = |name: &str| answer[name].as_str().filter(|part| !part.is_empty());
        let (Some(id), Some(secret), Some(token), Some(expiration)) = (
            part("AccessKeyId"),
            part("SecretAccessKey"),
            part("Token"),
            answer
                .get("Expiration")
                .and_then(Value::as_str)
                .and_then(parse_date),
        ) else {
            fail!("Amazon ECS returned incomplete credentials of the task role.");
        };
        Ok(Credentials {
            access_key_id: id.to_owned(),
            secret_access_key: secret.to_owned(),
            session_token: Some(token.to_owned()),
            expiration: Some(expiration),
        })
    }

    async fn google(
        direct: &dyn Transport,
        transport: &dyn Transport,
        role_arn: &str,
        region: &str,
    ) -> Result<Credentials> {
        // The role takes a token that was made out for itself, and for no other purpose.
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("audience", role_arn)
            .append_pair("format", "full")
            .finish();
        let request = Request::get(address(&format!("{METADATA}?{query}"))?)
            .header("metadata-flavor", "Google");
        let token = told(direct, request).await?.read(LIMIT).await?;
        let token = String::from_utf8_lossy(&token);
        assume_with_token(transport, region, role_arn, token.trim()).await
    }

    /// `direct` reaches the platform's own servers, past any proxy, and `transport` AWS.
    pub fn provider(
        self,
        direct: Rc<dyn Transport>,
        transport: Rc<dyn Transport>,
    ) -> CredentialsProvider {
        let role = Rc::new(self);
        Rc::new(move || -> LocalBoxFuture<'static, Result<Credentials>> {
            let (role, direct) = (Rc::clone(&role), Rc::clone(&direct));
            let transport = Rc::clone(&transport);
            Box::pin(async move {
                match &*role {
                    Self::Container(path) => Self::container(&*direct, path).await,
                    Self::Google { role_arn, region } => {
                        Self::google(&*direct, &*transport, role_arn, region).await
                    }
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use async_trait::async_trait;

    use super::*;

    /// Answers with what the test expects next, and keeps what it was asked.
    struct Server {
        answers: RefCell<Vec<Response>>,
        asked: RefCell<Vec<Request>>,
    }

    impl Server {
        fn new(answers: Vec<Response>) -> Rc<Self> {
            Rc::new(Self {
                answers: RefCell::new(answers),
                asked: RefCell::default(),
            })
        }
    }

    #[async_trait(?Send)]
    impl Transport for Server {
        async fn send(&self, request: Request) -> Result<Response> {
            self.asked.borrow_mut().push(request);
            Ok(self.answers.borrow_mut().remove(0))
        }
        fn elapsed(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_container_has_the_credentials_of_its_task_role() -> Result<()> {
        let whole = r#"{"RoleArn":"arn:aws:iam::999999999999:role/TenkaCloud-Operator",
            "AccessKeyId":"ASIAEXAMPLE","SecretAccessKey":"secret","Token":"token",
            "Expiration":"2026-12-26T06:00:00Z"}"#;
        let part = r#"{"AccessKeyId":"ASIAEXAMPLE","SecretAccessKey":"secret"}"#;
        let answers = [(200, whole), (200, part), (403, "{}")];
        let direct = Server::new(
            answers
                .map(|(status, body)| Response::new(status, body))
                .into(),
        );
        let nobody = Server::new(Vec::new());
        let role = PlatformRole::Container("/v2/credentials/0123".to_owned());
        let provider = role.provider(Rc::clone(&direct) as _, Rc::clone(&nobody) as _);
        let credentials = provider().await?;
        assert_eq!(credentials.access_key_id, "ASIAEXAMPLE");
        assert_eq!(credentials.session_token.as_deref(), Some("token"));
        assert_eq!(credentials.expiration, parse_date("2026-12-26T06:00:00Z"));
        let asked = direct.asked.borrow()[0].url.to_string();
        assert_eq!(asked, "http://169.254.170.2/v2/credentials/0123");
        assert!(
            provider()
                .await
                .is_err_and(|error| error.to_string().contains("incomplete"))
        );
        assert!(
            provider()
                .await
                .is_err_and(|error| error.to_string().contains("HTTP 403"))
        );
        assert!(nobody.asked.borrow().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn google_vouches_for_whoever_runs_the_service() -> Result<()> {
        let issued = "<AssumeRoleWithWebIdentityResponse><AssumeRoleWithWebIdentityResult>\
            <Credentials><AccessKeyId>ASIAGOOGLE</AccessKeyId><SecretAccessKey>s</SecretAccessKey>\
            <SessionToken>t</SessionToken><Expiration>2026-12-26T06:00:00Z</Expiration></Credentials>\
            </AssumeRoleWithWebIdentityResult></AssumeRoleWithWebIdentityResponse>";
        let refused = "<ErrorResponse><Error><Code>AccessDenied</Code>\
            <Message>Not authorized to perform sts:AssumeRoleWithWebIdentity</Message></Error></ErrorResponse>";
        let direct = Server::new(vec![
            Response::new(200, "header.claims.signature\n"),
            Response::new(200, "header.claims.signature\n"),
        ]);
        let amazon = Server::new(vec![
            Response::new(200, issued),
            Response::new(403, refused),
        ]);
        let role = PlatformRole::Google {
            role_arn: "arn:aws:iam::999999999999:role/TenkaCloud-Operator".to_owned(),
            region: "ap-northeast-1".to_owned(),
        };
        let provider = role.provider(Rc::clone(&direct) as _, Rc::clone(&amazon) as _);
        assert_eq!(provider().await?.access_key_id, "ASIAGOOGLE");
        {
            let asked = direct.asked.borrow();
            assert_eq!(asked[0].header_value("metadata-flavor"), Some("Google"));
            let audience = asked[0].url.query_pairs().next();
            let audience = audience.map(|(name, value)| format!("{name}={value}"));
            let own = "audience=arn:aws:iam::999999999999:role/TenkaCloud-Operator";
            assert_eq!(audience.as_deref(), Some(own));
            let asked = amazon.asked.borrow();
            assert_eq!(
                asked[0].url.as_str(),
                "https://sts.ap-northeast-1.amazonaws.com/"
            );
            let form = String::from_utf8_lossy(&asked[0].body).into_owned();
            assert!(
                form.contains("WebIdentityToken=header.claims.signature&")
                    || form.ends_with("WebIdentityToken=header.claims.signature"),
                "{form}"
            );
        }
        let denied = provider().await.map(drop).unwrap_err().to_string();
        assert!(denied.starts_with("Not authorized"), "{denied}");
        Ok(())
    }
}
