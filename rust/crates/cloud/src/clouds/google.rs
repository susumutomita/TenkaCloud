//! Google Cloud's Infrastructure Manager: one Terraform module that it applies and destroys.
//!
//! No key of Google Cloud exists here. The operator vouches for an AWS identity of its own for every
//! organization, which is exchanged for a token of the team's service account. The team allowed that
//! one identity by workload identity federation, as it allows one `ExternalId` in AWS.

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use tenkacloud_core::connections::Google;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::{encode_uri_component, sha256_hex};
use tenkacloud_https::message::Request;

use super::provider::{
    Answer, Api, OWNER, Order, Output, Phase, Provider, Token, address, decided, json, plain,
    reason,
};
use crate::aws::OperatorSts;
use crate::sigv4::authorize;

const CONFIG: &str = "https://config.googleapis.com/v1";
const STORAGE: &str = "https://storage.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const TOKEN_MS: i64 = 3_600_000;

/// An identity for which nobody but this service vouches, and which belongs to no organization.
const STRANGER: &str = "tc-stranger";

/// As whom the operator enters the Google Cloud of an organization's teams.
#[derive(Clone)]
pub struct Operator {
    pub(crate) sts: OperatorSts,
    pub(crate) account_id: String,
    /// The organization's own, which no other organization of this operator can take.
    pub(crate) name: String,
}

impl Operator {
    /// What the team's service account has to trust, and nothing else.
    pub fn arn(&self) -> String {
        let Self {
            account_id, name, ..
        } = self;
        format!("arn:aws:sts::{account_id}:federated-user/{name}")
    }
}

pub(super) struct InfrastructureManager {
    pub api: Api,
    pub connection: Google,
    pub operator: Operator,
    /// Keeps the modules of one organization apart from those of others in the same bucket.
    pub organization: String,
    pub token: Token,
}

impl InfrastructureManager {
    /// A request to AWS that only the bearer of the identity can sign, made out for this one
    /// audience.
    async fn subject_token(&self, name: &str) -> Result<String> {
        let sts = &self.operator.sts;
        let region = &sts.region;
        let credentials = sts.vouch(name).await?.complete()?;
        let url = format!(
            "https://sts.{region}.amazonaws.com/?Action=GetCallerIdentity&Version=2011-06-15"
        );
        let request = Request::post(address(&url)?, "").header(
            "x-goog-cloud-target-resource",
            self.connection.wif_audience.clone(),
        );
        let now = self.api.platform.now();
        let signed = authorize(request, &credentials, region, "sts", now)?;
        let headers: Vec<Value> = signed
            .headers
            .iter()
            .map(|(key, value)| match key.as_str() {
                // As Google's documentation and its own clients write it.
                "authorization" => json!({ "key": "Authorization", "value": value }),
                key => json!({ "key": key, "value": value }),
            })
            .collect();
        let token = json!({ "url": url, "method": signed.method, "headers": headers });
        Ok(encode_uri_component(&token.to_string()))
    }

    /// What the team's service account answers to an identity, and what it was asked for.
    async fn admitted(&self, name: &str) -> Result<(&'static str, Answer)> {
        let exchange = json!({
            "audience": self.connection.wif_audience,
            "grantType": "urn:ietf:params:oauth:grant-type:token-exchange",
            "requestedTokenType": "urn:ietf:params:oauth:token-type:access_token",
            "scope": SCOPE,
            "subjectTokenType": "urn:ietf:params:aws:token-type:aws4_request",
            "subjectToken": self.subject_token(name).await?,
        });
        let url = address("https://sts.googleapis.com/v1/token")?;
        let answer = self.api.send(json("POST", url, &exchange)).await?;
        if !answer.ok() {
            return Ok(("this organization's AWS identity", answer));
        }
        let Some(federated) = answer.body["access_token"].as_str() else {
            fail!("Google Cloud returned no federated token.");
        };
        let account = &self.connection.service_account_email;
        let url = address(&format!(
            "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/{account}:generateAccessToken"
        ))?;
        let wanted = json!({ "scope": [SCOPE], "lifetime": "3600s" });
        let request =
            json("POST", url, &wanted).header("authorization", format!("Bearer {federated}"));
        let answer = self.api.send(request).await?;
        Ok(("a token of the service account", answer))
    }

    /// Fails for a service account that would let every organization of this operator in.
    async fn assert_trusts_nobody_else(&self) -> Result<()> {
        let (doing, answer) = self.admitted(STRANGER).await?;
        match answer.status {
            200..=299 => Err(decided(format!(
                "The Google Cloud service account also trusts other identities of this service's operator. Let it trust only {}.",
                self.operator.arn()
            ))),
            400 | 401 | 403 | 404 => Ok(()),
            _ => Err(self.api.refused(doing, &answer)),
        }
    }

    async fn token(&self) -> Result<String> {
        let now = self.api.platform.now();
        if let Some(token) = self.token.current(now) {
            return Ok(token);
        }
        let (doing, answer) = self.admitted(&self.operator.name).await?;
        let own = self.api.accept(doing, answer)?;
        let Some(token) = own["accessToken"].as_str() else {
            fail!("Google Cloud returned no token of the service account.");
        };
        self.token.keep(token.to_owned(), now + TOKEN_MS);
        Ok(token.to_owned())
    }

    async fn send(&self, request: Request) -> Result<Answer> {
        let token = self.token().await?;
        let request = request.header("authorization", format!("Bearer {token}"));
        self.api.send(request).await
    }

    fn location(&self) -> String {
        let Google {
            project_id,
            location,
            ..
        } = &self.connection;
        format!("projects/{project_id}/locations/{location}")
    }
    fn deployment(&self, name: &str) -> String {
        format!("{}/deployments/{name}", self.location())
    }
    async fn state(&self, name: &str) -> Result<Answer> {
        let url = address(&format!("{CONFIG}/{}", self.deployment(name)))?;
        self.send(plain("GET", url)).await
    }

    /// Puts the module where Infrastructure Manager reads it, and names exactly these bytes. The
    /// same module is stored once, and never changed or removed: another team may use it.
    async fn blueprint(&self, order: &Order<'_>) -> Result<String> {
        let Some(bucket) = &self.connection.artifact_bucket else {
            fail!("The Google Cloud connection names no artifactBucket.");
        };
        let module = order.body["blueprint"].as_str().unwrap_or_default();
        let module = STANDARD.decode(module);
        let Some(module) = module.ok().filter(|module| !module.is_empty()) else {
            fail!("The pinned Terraform module is damaged.");
        };
        let object = format!(
            "tenkacloud/{}/{}/{}/{}.zip",
            self.organization,
            order.team,
            order.problem_id,
            sha256_hex(&module)
        );
        let name = encode_uri_component(&object);
        let url = format!(
            "{STORAGE}/upload/storage/v1/b/{bucket}/o?uploadType=media&name={name}&ifGenerationMatch=0"
        );
        let request =
            Request::post(address(&url)?, module).header("content-type", "application/zip");
        let mut answer = self.send(request).await?;
        if answer.status == 412 {
            let url = format!("{STORAGE}/storage/v1/b/{bucket}/o/{name}?fields=generation");
            answer = self.send(plain("GET", address(&url)?)).await?;
        }
        let stored = self.api.accept("the Terraform module", answer)?;
        let generation = stored["generation"].as_str();
        let digits = |text: &&str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_digit());
        let Some(generation) = generation.filter(digits) else {
            fail!("Google Cloud Storage named no generation of the Terraform module.");
        };
        Ok(format!("gs://{bucket}/{object}#{generation}"))
    }
}

#[async_trait(?Send)]
impl Provider for InfrastructureManager {
    async fn look(&self, name: &str, owner: &str) -> Result<Phase> {
        let answer = self.state(name).await?;
        if answer.status == 404 {
            return Ok(Phase::Absent);
        }
        let deployment = self.api.accept("the state of a deployment", answer)?;
        if deployment["labels"][OWNER] != owner.to_lowercase() {
            let message = format!("The deployment {name} does not belong to job {owner}.");
            return Err(decided(message));
        }
        let state = deployment["state"].as_str().unwrap_or_default();
        Ok(match state {
            "ACTIVE" => Phase::Ready,
            "FAILED" | "SUSPENDED" => {
                let why = reason(&deployment["stateDetail"])
                    .or_else(|| reason(&deployment["errorCode"]))
                    .unwrap_or_else(|| "no reason given".into());
                Phase::Failed(why)
            }
            "DELETING" => Phase::Deleting,
            "DELETED" => Phase::Absent,
            _ => Phase::Working,
        })
    }

    async fn outputs(&self, name: &str, _body: &Value) -> Result<Vec<Output>> {
        let answer = self.state(name).await?;
        let deployment = self.api.accept("the state of a deployment", answer)?;
        let own = format!("{}/revisions/", self.deployment(name));
        let foreign = || Fault::internal("Google Cloud named the revision of another deployment.");
        let revision = deployment["latestRevision"].as_str().ok_or_else(foreign)?;
        let id = revision.strip_prefix(&own).ok_or_else(foreign)?;
        if id.is_empty() || id.contains(['/', '?', '#', '.']) {
            return Err(foreign());
        }
        let url = address(&format!("{CONFIG}/{revision}"))?;
        let answer = self.send(plain("GET", url)).await?;
        let revision = self.api.accept("the outputs of a deployment", answer)?;
        let outputs = revision["applyResults"]["outputs"].as_object();
        let outputs = outputs.into_iter().flatten().filter_map(|(name, output)| {
            Output::new(
                name,
                output.get("value"),
                output["sensitive"] == Value::Bool(true),
            )
        });
        Ok(outputs.collect())
    }

    async fn deploy(&self, order: &Order<'_>) -> Result<()> {
        self.assert_trusts_nobody_else().await?;
        let source = self.blueprint(order).await?;
        let inputs = order.parameters([
            "tenkacloud_name_prefix",
            "tenkacloud_problem_id",
            "tenkacloud_team",
        ]);
        let inputs = inputs.into_iter();
        let inputs: Map<String, Value> = inputs
            .map(|(name, value)| (name, json!({ "inputValue": value })))
            .collect();
        let Google {
            project_id,
            service_account_email,
            ..
        } = &self.connection;
        let account = format!("projects/{project_id}/serviceAccounts/{service_account_email}");
        let body = json!({
            "serviceAccount": account,
            "labels": { OWNER: order.owner.to_lowercase() },
            "terraformBlueprint": { "gcsSource": source, "inputValues": inputs },
        });
        let url = address(&format!(
            "{CONFIG}/{}/deployments?deploymentId={}",
            self.location(),
            order.name
        ))?;
        let answer = self.send(json("POST", url, &body)).await?;
        self.api.accept("a new deployment", answer).map(drop)
    }

    /// `force` also removes the revisions, without which no deployment is ever deleted.
    async fn remove(&self, name: &str) -> Result<()> {
        let url = address(&format!(
            "{CONFIG}/{}?force=true&deletePolicy=DELETE",
            self.deployment(name)
        ))?;
        let answer = self.send(plain("DELETE", url)).await?;
        if answer.status == 404 {
            return Ok(());
        }
        self.api.accept("to delete a deployment", answer).map(drop)
    }
}
