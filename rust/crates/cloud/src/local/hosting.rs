//! The operator's own account, for a service that runs there as a function: what the command needs
//! that sets it up, and what the function itself may do.

use std::rc::Rc;

use roxmltree::Document;
use serde_json::{Map, Value, json};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_https::sigv4::Credentials;
use url::Url;

use super::stacks::{Stacks, Wanted, failed};
use crate::aws::{
    Answer, AwsApi, Client, CloudFormation, Identity, OperatorSts, Stack, elements, json_error,
    members, result, scalar,
};
use crate::validate;

const TIMEOUT_MS: u64 = 20_000;
/// The executable is sent in one piece, over whatever line the operator has.
const UPLOAD_MS: u64 = 15 * 60_000;
/// Every stack of a service has its name in this tag.
const SERVICE_TAG: &str = "TenkaCloud:Service";

/// What a stack says of the service in it.
pub struct HostedStack {
    pub outputs: Vec<(String, String)>,
    pub parameters: Vec<(String, String)>,
    /// Its creation or its deletion failed. Bringing it up to date deletes it first.
    pub failed: bool,
}

impl From<Stack> for HostedStack {
    fn from(stack: Stack) -> Self {
        Self {
            failed: failed(&stack),
            outputs: stack.outputs,
            parameters: stack.parameters,
        }
    }
}

/// The account, as `identity` enters it.
pub struct OwnAccount {
    api: AwsApi,
    pub region: String,
    identity: Identity,
}

/// The answer, if its status says that it is one. `refusal` reads why it is none.
fn taken(
    operation: &str,
    answer: Answer,
    refusal: impl FnOnce(&[u8]) -> Option<(String, String)>,
) -> Result<Vec<u8>> {
    let Answer { status, body, .. } = answer;
    if (200..300).contains(&status) {
        return Ok(body);
    }
    match refusal(&body) {
        Some((code, message)) => fail!("{operation} failed: {code}: {message}"),
        None => fail!("{operation} failed (HTTP {status})."),
    }
}

/// Why Amazon S3 refuses a request.
fn storage_refusal(body: &[u8]) -> Option<(String, String)> {
    let document = Document::parse(std::str::from_utf8(body).ok()?).ok()?;
    let error = document.root_element();
    let part = |name| scalar(error, name).ok().flatten();
    Some((part("Code")?, part("Message")?))
}

impl OwnAccount {
    /// `endpoint` stands in for all services of AWS, if there is one.
    pub fn new(
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
        endpoint: Option<String>,
        region: &str,
        identity: Identity,
    ) -> Self {
        let api = AwsApi {
            simulator: endpoint,
            transport,
            platform,
        };
        Self {
            api,
            region: region.to_owned(),
            identity,
        }
    }

    fn client<'a>(&'a self, service: &'static str, credentials: &'a Credentials) -> Client<'a> {
        Client {
            service,
            region: &self.region,
            credentials,
        }
    }

    async fn credentials(&self) -> Result<Credentials> {
        self.identity.credentials(&*self.api.platform).await
    }

    fn url(&self, service: &'static str, path: &str) -> Result<Url> {
        let base = self.api.address(service, &self.region)?;
        base.join(path)
            .map_err(|_| Fault::internal("The AWS request address is invalid."))
    }

    async fn send(&self, service: &'static str, request: Request, limit: u64) -> Result<Answer> {
        let credentials = self.credentials().await?;
        let client = self.client(service, &credentials);
        self.api.repeated(&client, request, limit).await
    }

    fn operator(&self) -> OperatorSts {
        OperatorSts {
            api: self.api.clone(),
            region: self.region.clone(),
            operator: self.identity.clone(),
        }
    }

    /// The ID of the account, and as whom this enters it.
    pub async fn caller(&self) -> Result<(String, String)> {
        let caller = self.operator().caller().await?;
        if !validate::account(&caller.account) {
            fail!("AWS did not say whose credentials these are.");
        }
        Ok((caller.account, caller.arn))
    }

    async fn parameters(&self, operation: &str, body: Value) -> Result<Option<Value>> {
        let request = Request::post(self.url("ssm", "")?, body.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        let Answer { status, body, .. } = self.send("ssm", request, TIMEOUT_MS).await?;
        let body: Map<String, Value> = serde_json::from_slice(&body)
            .map_err(|_| Fault::internal(format!("{operation} returned invalid JSON.")))?;
        if (200..300).contains(&status) {
            return Ok(Some(body.into()));
        }
        let error = json_error(operation, status, &body);
        match &error.code {
            Some(code) if code.ends_with("ParameterNotFound") => Ok(None),
            _ => Err(error.into()),
        }
    }

    /// A secret of the Systems Manager Parameter Store, unless there is none of that name.
    pub async fn secret(&self, name: &str) -> Result<Option<String>> {
        let which = json!({ "Name": name, "WithDecryption": true });
        let found = self.parameters("GetParameter", which).await?;
        let value = found.as_ref().map(|found| &found["Parameter"]["Value"]);
        Ok(value.and_then(Value::as_str).map(str::to_owned))
    }

    /// Keeps a secret there, encrypted with the key that AWS manages for the account, and returns
    /// the number of its version.
    pub async fn keep(&self, name: &str, secret: &str) -> Result<u64> {
        let parameter = json!({
            "Name": name, "Value": secret, "Type": "SecureString", "Overwrite": true,
        });
        let kept = self.parameters("PutParameter", parameter).await?;
        let version = kept.as_ref().and_then(|kept| kept["Version"].as_u64());
        version.ok_or_else(|| Fault::internal("PutParameter returned an invalid answer."))
    }

    pub async fn forget(&self, name: &str) -> Result<()> {
        let which = json!({ "Name": name });
        self.parameters("DeleteParameter", which).await.map(drop)
    }

    /// How many requests an HTTP API of API Gateway lets through each second, and how many at once.
    pub async fn limit(&self, api: &str, rate: u32, burst: u32) -> Result<()> {
        // The name of the stage whose address has no path is $default.
        let url = self.url("apigateway", &format!("v2/apis/{api}/stages/%24default"))?;
        let settings = json!({
            "defaultRouteSettings": { "throttlingRateLimit": rate, "throttlingBurstLimit": burst },
        });
        let mut request = Request::post(url, settings.to_string());
        request.method = "PATCH";
        let request = request.header("content-type", "application/json");
        let answer = self.send("apigateway", request, TIMEOUT_MS).await?;
        self.told("UpdateStage", answer).map(drop)
    }

    fn told(&self, operation: &str, answer: Answer) -> Result<Vec<u8>> {
        let status = answer.status;
        taken(operation, answer, |body| {
            let body = serde_json::from_slice(body).ok()?;
            let error = json_error(operation, status, &body);
            Some((error.code.unwrap_or_default(), error.fault.to_string()))
        })
    }

    /// The same account in another region.
    pub fn elsewhere(&self, region: &str) -> Self {
        Self {
            api: self.api.clone(),
            region: region.to_owned(),
            identity: self.identity.clone(),
        }
    }

    async fn settings(&self) -> Result<Answer> {
        let request = Request::get(self.url("lambda", "2016-08-19/account-settings/")?);
        self.send("lambda", request, TIMEOUT_MS).await
    }

    /// Whether the organization that the account belongs to lets it use this region. AWS itself can
    /// set one up around a new account.
    pub async fn allowed(&self) -> Result<bool> {
        let Answer { status, body, .. } = self.settings().await?;
        // What else is missing is said by whatever needs it.
        let why = String::from_utf8_lossy(&body);
        Ok(status != 403 || !why.contains("service control policy"))
    }

    /// How many functions of the account may run at once that no other one keeps for itself.
    pub async fn unreserved(&self) -> Result<u64> {
        let operation = "GetAccountSettings";
        let answer = self.settings().await?;
        let body: Value = serde_json::from_slice(&self.told(operation, answer)?)?;
        let free = &body["AccountLimit"]["UnreservedConcurrentExecutions"];
        let invalid = || Fault::internal(format!("{operation} returned an invalid answer."));
        free.as_u64().ok_or_else(invalid)
    }

    /// Whether this alarm of CloudWatch lasts.
    pub async fn alarmed(&self, alarm: &str) -> Result<bool> {
        let fields = [
            ("StateValue".to_owned(), "ALARM".to_owned()),
            ("AlarmNames.member.1".to_owned(), alarm.to_owned()),
        ];
        let credentials = self.credentials().await?;
        let client = self.client("monitoring", &credentials);
        let action = "DescribeAlarms";
        let answer = self
            .api
            .query(&client, "2010-08-01", action, &fields, TIMEOUT_MS);
        let alarms = result(action, &answer.await?, |node| {
            Ok(members(node, "MetricAlarms").len())
        })?;
        Ok(alarms > 0)
    }

    pub async fn upload(&self, bucket: &str, name: &str, content: Vec<u8>) -> Result<()> {
        let mut request = Request::post(self.url("s3", &format!("{bucket}/{name}"))?, content);
        request.method = "PUT";
        let answer = self.send("s3", request, UPLOAD_MS).await?;
        taken("PutObject", answer, storage_refusal).map(drop)
    }

    /// Deletes every object of the bucket but those whose names begin with one of `kept`.
    pub async fn clean(&self, bucket: &str, kept: &[&str]) -> Result<()> {
        // More than 1,000 objects come in parts, but one command leaves a few of them at most.
        let request = Request::get(self.url("s3", &format!("{bucket}?list-type=2"))?);
        let answer = self.send("s3", request, TIMEOUT_MS).await?;
        let body = taken("ListObjectsV2", answer, storage_refusal)?;
        let body = String::from_utf8_lossy(&body);
        let listed = Document::parse(&body)
            .map_err(|_| Fault::internal("ListObjectsV2 returned an invalid answer."))?;
        for object in elements(listed.root_element(), "Contents") {
            let Some(name) = scalar(object, "Key")?
                .filter(|name| !kept.iter().any(|kept| name.starts_with(kept)))
            else {
                continue;
            };
            let mut request = Request::get(self.url("s3", &format!("{bucket}/{name}"))?);
            request.method = "DELETE";
            let answer = self.send("s3", request, TIMEOUT_MS).await?;
            taken("DeleteObject", answer, storage_refusal)?;
        }
        Ok(())
    }

    fn stacks(&self) -> Stacks {
        Stacks(CloudFormation::operator(&self.operator()))
    }

    /// The stack `name` of the service, unless there is none. This changes nothing.
    pub async fn hosted(&self, name: &str) -> Result<Option<HostedStack>> {
        let found = own(name, self.stacks().at_rest(name).await?)?;
        Ok(found.map(HostedStack::from))
    }

    /// Creates the stack, or brings it up to date. A parameter without a value keeps the one it has.
    /// Another stack of that name is never touched.
    pub async fn host(
        &self,
        name: &str,
        template: &str,
        mut parameters: Vec<(String, Option<String>)>,
    ) -> Result<HostedStack> {
        let stacks = self.stacks();
        let earlier = own(name, stacks.at_rest(name).await?)?;
        let earlier = stacks.usable(earlier).await?;
        let known = earlier.as_ref().map(|earlier| &*earlier.parameters);
        let known = known.unwrap_or_default();
        // One that is new has the template's own value.
        let known = |name: &String| known.iter().any(|(known, _)| known == name);
        parameters.retain(|(name, value)| value.is_some() || known(name));
        let wanted = Wanted {
            name,
            template,
            parameters,
            tags: &[(SERVICE_TAG, name)],
        };
        stacks.put(wanted, earlier).await.map(HostedStack::from)
    }

    pub async fn remove(&self, name: &str) -> Result<()> {
        self.stacks().delete(name).await
    }
}

fn own(name: &str, stack: Option<Stack>) -> Result<Option<Stack>> {
    if stack
        .as_ref()
        .is_some_and(|stack| !stack.tagged(SERVICE_TAG, name))
    {
        fail!("Stack {name} is not a service of TenkaCloud, so it stays as it is.");
    }
    Ok(stack)
}
