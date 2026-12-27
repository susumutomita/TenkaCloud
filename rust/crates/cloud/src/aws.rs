//! The STS, CloudFormation, SSM and Lambda operations this host sends, to AWS or to one loopback Simulator.

use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use roxmltree::{Document, Node};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tenkacloud_core::cloud::normalize_simulator_endpoint;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::js::parse_date;
use tenkacloud_core::platform::Platform;
use url::{Url, form_urlencoded};

use crate::sigv4::{Credentials, sign};
use crate::validate;
use tenkacloud_https::message::{Request, Response, Transport, within};

const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
/// The Simulator answers a stack mutation when it has finished, within its own five-minute budget.
const STACK_TIMEOUT_MS: u64 = 10 * 60_000;
const STS_TIMEOUT_MS: u64 = 60_000;
const STS_VERSION: &str = "2011-06-15";
/// AWS itself answers a stack mutation when it has begun.
const AMAZON_TIMEOUT_MS: u64 = 30_000;
/// How often AWS is asked before a busy or lost answer counts as one.
const ATTEMPTS: u32 = 4;

/// A failed call; `code` is set when the service itself answered with an error.
#[derive(Debug, Clone)]
pub struct AwsError {
    pub code: Option<String>,
    /// Certainly nothing was done: the service said so, and no earlier attempt may have been taken.
    pub refused: bool,
    pub fault: Fault,
}

impl AwsError {
    pub fn does_not_exist(&self) -> bool {
        self.fault.to_string().contains("does not exist")
    }
    pub fn nothing_to_update(&self) -> bool {
        let message = "No updates are to be performed";
        self.code.as_deref() == Some("ValidationError") && self.fault.to_string().contains(message)
    }
    pub fn already_exists(&self) -> bool {
        self.code.as_deref() == Some("AlreadyExistsException")
    }
}

impl From<Fault> for AwsError {
    fn from(fault: Fault) -> Self {
        Self {
            code: None,
            refused: false,
            fault,
        }
    }
}

impl From<AwsError> for Fault {
    fn from(error: AwsError) -> Self {
        error.fault
    }
}

pub type AwsResult<T> = std::result::Result<T, AwsError>;

/// What a Simulator offers beyond AWS.
#[derive(Clone)]
pub struct SimulatorApi {
    origin: String,
    pub transport: Rc<dyn Transport>,
    pub platform: Rc<dyn Platform>,
}

impl SimulatorApi {
    pub fn new(
        endpoint: &str,
        transport: Rc<dyn Transport>,
        platform: Rc<dyn Platform>,
    ) -> Result<Self> {
        Ok(Self {
            origin: normalize_simulator_endpoint(endpoint)?,
            transport,
            platform,
        })
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn url(&self, path: &str) -> Result<Url> {
        Url::parse(&format!("{}{path}", self.origin))
            .map_err(|_| Fault::internal("The Simulator request path is invalid."))
    }
    pub async fn send(&self, request: Request) -> Result<Response> {
        self.transport.send(request).await
    }
    /// The AWS services it stands in for.
    pub fn services(&self) -> AwsApi {
        AwsApi {
            simulator: Some(self.origin.clone()),
            transport: Rc::clone(&self.transport),
            platform: Rc::clone(&self.platform),
        }
    }
}

/// Every signed request goes through one of these: to AWS itself, or to the Simulator at an origin.
#[derive(Clone)]
pub struct AwsApi {
    pub simulator: Option<String>,
    pub transport: Rc<dyn Transport>,
    pub platform: Rc<dyn Platform>,
}

pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    /// An earlier attempt whose outcome nobody knows may have been taken.
    doubtful: bool,
}

/// Whether AWS refused a request only because it is busy. Its answer is XML or JSON.
fn busy(status: u16, body: &[u8]) -> bool {
    let codes = [
        "Throttling",
        "ThrottlingException",
        "ThrottledException",
        "RequestLimitExceeded",
        "TooManyRequestsException",
    ];
    status == 429
        || status >= 500
        || (status >= 400
            && std::str::from_utf8(body).is_ok_and(|body| {
                codes.iter().any(|code| {
                    body.contains(&format!("<Code>{code}</Code>"))
                        || body.contains(&format!("\"{code}\""))
                        || body.contains(&format!("#{code}\""))
                })
            }))
}

impl AwsApi {
    pub fn url(&self, client: &Client<'_>) -> Result<Url> {
        self.address(client.service, client.region)
    }

    /// Where a service of AWS answers in a region.
    pub fn address(&self, service: &str, region: &str) -> Result<Url> {
        let address = match &self.simulator {
            Some(origin) => format!("{origin}/"),
            None if validate::region(region) => {
                format!("https://{service}.{region}.amazonaws.com/")
            }
            None => fail!("{region} is not a region of AWS."),
        };
        Url::parse(&address).map_err(|_| Fault::internal("The AWS request address is invalid."))
    }

    pub async fn query(
        &self,
        client: &Client<'_>,
        version: &str,
        action: &str,
        fields: &[(String, String)],
        timeout: u64,
    ) -> AwsResult<String> {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("Action", action)
            .append_pair("Version", version);
        for (name, value) in fields {
            form.append_pair(name, value);
        }
        let request = Request::post(self.url(client)?, form.finish())
            .header("content-type", "application/x-www-form-urlencoded");
        let answer = self.repeated(client, request, timeout).await?;
        let body = String::from_utf8(answer.body)
            .map_err(|_| Fault::internal(format!("{action} returned text that is not UTF-8.")))?;
        if (200..300).contains(&answer.status) {
            return Ok(body);
        }
        let error = xml_error(action, answer.status, &body);
        Err(AwsError {
            refused: error.refused && !answer.doubtful,
            ..error
        })
    }

    /// Asks again while AWS is busy or its answer gets lost. Only for a request that does the same
    /// when it arrives twice.
    pub async fn repeated(
        &self,
        client: &Client<'_>,
        request: Request,
        timeout: u64,
    ) -> Result<Answer> {
        let (mut attempt, mut doubtful) = (1, false);
        loop {
            let answer = self.signed(client, request.clone(), timeout).await;
            let (settled, taken) = match &answer {
                Ok((status, body)) => (!busy(*status, body), *status >= 500),
                Err(_) => (false, true),
            };
            if settled || attempt == ATTEMPTS || self.simulator.is_some() {
                return answer.map(|(status, body)| Answer {
                    status,
                    body,
                    doubtful,
                });
            }
            doubtful |= taken;
            let mut jitter = [0];
            self.platform.random(&mut jitter);
            let pause = (250_u64 << attempt) + u64::from(jitter[0]);
            self.platform.sleep(pause).await;
            attempt += 1;
        }
    }

    fn sign(&self, client: &Client<'_>, request: Request) -> Result<Request> {
        let now = self.platform.now();
        sign(
            request,
            client.credentials,
            client.region,
            client.service,
            now,
        )
    }

    async fn signed(
        &self,
        client: &Client<'_>,
        request: Request,
        timeout: u64,
    ) -> Result<(u16, Vec<u8>)> {
        let request = self.sign(client, request)?;
        within(&*self.transport, timeout, async {
            let response = self.transport.send(request).await?;
            Ok((response.status, response.read(RESPONSE_LIMIT).await?))
        })
        .await
    }
}

/// The error in a JSON answer.
pub fn json_error(operation: &str, status: u16, body: &Map<String, Value>) -> AwsError {
    let text = |names: [&str; 3]| {
        names
            .iter()
            .find_map(|name| body.get(*name)?.as_str())
            .map(str::to_owned)
    };
    let message = text(["message", "Message", "errorMessage"])
        .unwrap_or_else(|| format!("{operation} failed (HTTP {status})."));
    let code = text(["__type", "code", "Code"]);
    AwsError {
        refused: code.is_some() && (400..500).contains(&status),
        code,
        fault: Fault::Internal(message),
    }
}

pub struct Client<'a> {
    pub service: &'static str,
    pub region: &'a str,
    pub credentials: &'a Credentials,
}

pub fn elements<'a, 'd>(node: Node<'a, 'd>, name: &'a str) -> impl Iterator<Item = Node<'a, 'd>> {
    node.children()
        .filter(move |child| child.is_element() && child.tag_name().name() == name)
}

/// The text of a scalar member. A repeated or nested one is not an answer to interpret.
pub fn scalar(node: Node<'_, '_>, name: &str) -> Result<Option<String>> {
    let mut found = elements(node, name);
    let Some(element) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() || element.children().any(|child| child.is_element()) {
        fail!("AWS returned an ambiguous {name} element.");
    }
    Ok(Some(
        element
            .children()
            .filter_map(|child| child.text().filter(|_| child.is_text()))
            .collect(),
    ))
}

pub fn members<'a, 'd>(node: Node<'a, 'd>, list: &'a str) -> Vec<Node<'a, 'd>> {
    elements(node, list)
        .flat_map(|list| elements(list, "member"))
        .collect()
}

fn xml_error(action: &str, status: u16, body: &str) -> AwsError {
    let parsed = Document::parse(body).ok().and_then(|document| {
        let error = elements(document.root_element(), "Error").next()?;
        Some((
            scalar(error, "Code").ok()??,
            scalar(error, "Message").ok()??,
        ))
    });
    match parsed {
        Some((code, message)) => AwsError {
            code: Some(code),
            refused: (400..500).contains(&status),
            fault: Fault::Internal(message),
        },
        None => Fault::internal(format!("{action} failed (HTTP {status}).")).into(),
    }
}

/// Reads `<{action}Result>` of a successful Query response.
pub fn result<T>(
    action: &str,
    body: &str,
    read: impl FnOnce(Node<'_, '_>) -> Result<T>,
) -> AwsResult<T> {
    let invalid = || Fault::internal(format!("{action} returned an invalid response."));
    let document = Document::parse(body).map_err(|_| invalid())?;
    let root = document.root_element();
    if root.tag_name().name() != format!("{action}Response") {
        return Err(invalid().into());
    }
    let name = format!("{action}Result");
    let node = elements(root, &name).next().ok_or_else(invalid)?;
    Ok(read(node)?)
}

fn date(value: Option<String>, name: &str) -> Result<Option<i64>> {
    match value {
        None => Ok(None),
        Some(text) => match parse_date(&text) {
            Some(at) => Ok(Some(at)),
            None => fail!("AWS returned an invalid {name}."),
        },
    }
}

/// The name of a role session for a job, of which AWS takes no more than 64 characters. The end
/// of a job's ID is what no other job has.
pub fn session_name(prefix: &str, job_id: &str) -> String {
    let room = 64_usize.saturating_sub(prefix.len());
    let id = job_id.get(job_id.len().saturating_sub(room)..);
    format!("{prefix}{}", id.unwrap_or(job_id))
}

/// One `AssumeRole` request. The ExternalId is never optional.
pub struct AssumeRole<'a> {
    pub role_arn: &'a str,
    pub session_name: String,
    pub external_id: &'a str,
    pub duration_seconds: u32,
    /// Narrows what the role allows for this session.
    pub policy: Option<Value>,
}

/// Role credentials exactly as returned; callers decide what an absent part means.
pub struct Assumed {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
    pub expiration: Option<i64>,
}

impl Assumed {
    pub fn complete(self) -> Result<Credentials> {
        if [
            &self.access_key_id,
            &self.secret_access_key,
            &self.session_token,
        ]
        .iter()
        .any(|part| part.is_empty())
        {
            fail!("AWS STS returned incomplete credentials");
        }
        Ok(Credentials {
            access_key_id: self.access_key_id,
            secret_access_key: self.secret_access_key,
            session_token: Some(self.session_token),
            expiration: self.expiration,
        })
    }
}

/// A role of the operator's account without any permission, which names the organization of whoever
/// assumes it.
const IDENTITY_ROLE: &str = "TenkaCloud-Identity";

/// Credentials of `role_arn` for whom `token` names, which AWS learns from its issuer.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn assume_with_token(
    transport: &dyn Transport,
    region: &str,
    role_arn: &str,
    token: &str,
) -> Result<Credentials> {
    let action = "AssumeRoleWithWebIdentity";
    let mut form = form_urlencoded::Serializer::new(String::new());
    form.append_pair("Action", action)
        .append_pair("Version", STS_VERSION)
        .append_pair("RoleArn", role_arn)
        .append_pair("RoleSessionName", "tenkacloud")
        .append_pair("DurationSeconds", "3600")
        .append_pair("WebIdentityToken", token);
    let address = Url::parse(&format!("https://sts.{region}.amazonaws.com/"))
        .map_err(|_| Fault::internal("The AWS request address is invalid."))?;
    let request = Request::post(address, form.finish())
        .header("content-type", "application/x-www-form-urlencoded");
    let (status, body) = within(transport, AMAZON_TIMEOUT_MS, async {
        let response = transport.send(request).await?;
        Ok((response.status, response.read(RESPONSE_LIMIT).await?))
    })
    .await?;
    let body = String::from_utf8_lossy(&body);
    if status != 200 {
        return Err(xml_error(action, status, &body).into());
    }
    issued(action, &body)?.complete()
}

/// STS as the operator, whom competitor roles trust.
#[derive(Clone)]
pub struct OperatorSts {
    pub api: AwsApi,
    pub region: String,
    pub operator: Identity,
}

impl OperatorSts {
    async fn call(
        &self,
        action: &str,
        fields: &[(String, String)],
        timeout: u64,
    ) -> AwsResult<String> {
        let client = Client {
            service: "sts",
            region: &self.region,
            credentials: &self.operator.credentials(&*self.api.platform).await?,
        };
        self.api
            .query(&client, STS_VERSION, action, fields, timeout)
            .await
    }

    pub async fn caller(&self) -> AwsResult<Caller> {
        let action = "GetCallerIdentity";
        let body = self.call(action, &[], STS_TIMEOUT_MS).await?;
        result(action, &body, |node| {
            Ok(Caller {
                account: scalar(node, "Account")?.unwrap_or_default(),
                arn: scalar(node, "Arn")?.unwrap_or_default(),
            })
        })
    }

    pub async fn assume(&self, input: AssumeRole<'_>, timeout: Option<u64>) -> AwsResult<Assumed> {
        let action = "AssumeRole";
        let mut fields = vec![
            ("RoleArn".to_owned(), input.role_arn.to_owned()),
            ("RoleSessionName".to_owned(), input.session_name),
            (
                "DurationSeconds".to_owned(),
                input.duration_seconds.to_string(),
            ),
            ("ExternalId".to_owned(), input.external_id.to_owned()),
        ];
        if let Some(policy) = input.policy {
            fields.push(("Policy".to_owned(), policy.to_string()));
        }
        let body = self
            .call(action, &fields, timeout.unwrap_or(STS_TIMEOUT_MS))
            .await?;
        issued(action, &body)
    }

    /// The identity of `name` for which [`Self::vouch`] vouches.
    pub fn vouched(&self, account_id: &str, name: &str) -> String {
        let by = match self.operator {
            Identity::Fixed(_) => "federated-user".to_owned(),
            Identity::Session(_) => format!("assumed-role/{IDENTITY_ROLE}"),
        };
        format!("arn:aws:sts::{account_id}:{by}/{name}")
    }

    /// Credentials that may do nothing at all, and only say that the operator vouches for `name`.
    pub async fn vouch(&self, account_id: &str, name: &str) -> AwsResult<Assumed> {
        if let Identity::Session(_) = self.operator {
            // AWS lets only a user, not a role, name an identity by itself.
            let role = AssumeRole {
                role_arn: &format!("arn:aws:iam::{account_id}:role/{IDENTITY_ROLE}"),
                session_name: name.to_owned(),
                external_id: name,
                duration_seconds: 900,
                policy: None,
            };
            return self.assume(role, None).await;
        }
        let action = "GetFederationToken";
        let fields = [
            ("Name".to_owned(), name.to_owned()),
            ("DurationSeconds".to_owned(), "900".to_owned()),
        ];
        let body = self.call(action, &fields, STS_TIMEOUT_MS).await?;
        issued(action, &body)
    }
}

/// The credentials that STS issued.
fn issued(action: &str, body: &str) -> AwsResult<Assumed> {
    result(action, body, |node| {
        let credentials = elements(node, "Credentials").next();
        let part = |name: &str| -> Result<String> {
            let value = credentials.map(|node| scalar(node, name)).transpose()?;
            Ok(value.flatten().unwrap_or_default())
        };
        let expiration = credentials
            .map(|node| scalar(node, "Expiration"))
            .transpose()?
            .flatten();
        Ok(Assumed {
            access_key_id: part("AccessKeyId")?,
            secret_access_key: part("SecretAccessKey")?,
            session_token: part("SessionToken")?,
            expiration: date(expiration, "credential expiration")?,
        })
    })
}

/// Whom a set of credentials belongs to.
pub struct Caller {
    pub account: String,
    pub arn: String,
}

/// A resource as its stack names it.
#[derive(Debug, Default)]
pub struct StackResource {
    pub stack_id: String,
    pub logical_id: String,
    pub physical_id: String,
    pub resource_type: String,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct Stack {
    pub name: String,
    pub id: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub outputs: Vec<(String, String)>,
    pub tags: Vec<(String, String)>,
    /// The names of its parameters; a secret one hides its value.
    pub parameters: Vec<String>,
    /// When the creation or, once it was requested, the deletion began.
    pub since: Option<i64>,
}

impl Stack {
    pub fn tagged(&self, key: &str, value: &str) -> bool {
        self.tag(key) == Some(value)
    }
    pub fn tag(&self, key: &str) -> Option<&str> {
        let mut tags = self.tags.iter();
        let found = tags.find(|(name, _)| name == key);
        found.map(|(_, value)| value.as_str())
    }
}

pub struct NewStack<'a> {
    pub name: &'a str,
    pub template: &'a str,
    pub parameters: Vec<(String, String)>,
    pub tags: &'a [(&'a str, &'a str)],
    /// Makes a repeated request the same one.
    pub token: &'a str,
}

/// A parameter without a value keeps the one it has.
pub struct StackUpdate<'a> {
    pub stack: &'a str,
    /// `None` keeps the one it has.
    pub template: Option<&'a str>,
    pub parameters: Vec<(String, Option<String>)>,
    /// Makes a repeated request the same one, and names the events of this update.
    pub token: &'a str,
}

#[derive(Debug, Clone, Default)]
pub struct StackEvent {
    pub event_id: Option<String>,
    pub stack_id: Option<String>,
    pub logical_id: String,
    pub physical_id: Option<String>,
    /// The token of the request that caused it.
    pub token: Option<String>,
    pub resource_type: String,
    pub status: String,
    pub reason: Option<String>,
    pub timestamp: Option<i64>,
}

/// Issues the credentials of one role session; it must recheck that the caller may still use it.
pub type CredentialsProvider = Rc<dyn Fn() -> LocalBoxFuture<'static, Result<Credentials>>>;
/// Fails when the connection may no longer be used. Runs before every request.
pub type Guard = Rc<dyn Fn() -> Result<()>>;

/// Credentials that end, and what issues the next ones.
pub struct Renewed {
    provider: CredentialsProvider,
    current: std::cell::RefCell<Option<Credentials>>,
}

/// As whom requests are signed.
#[derive(Clone)]
pub enum Identity {
    Fixed(Credentials),
    Session(Rc<Renewed>),
}

impl Identity {
    pub fn session(provider: CredentialsProvider) -> Self {
        Self::Session(Rc::new(Renewed {
            provider,
            current: std::cell::RefCell::default(),
        }))
    }

    pub async fn credentials(&self, platform: &dyn Platform) -> Result<Credentials> {
        let Renewed { provider, current } = match self {
            Self::Fixed(credentials) => return Ok(credentials.clone()),
            Self::Session(renewed) => &**renewed,
        };
        let usable = current.borrow().clone().filter(|credentials| {
            credentials
                .expiration
                .is_none_or(|at| at - platform.now() >= RENEW_BEFORE_MS)
        });
        if let Some(credentials) = usable {
            return Ok(credentials);
        }
        let credentials = provider().await?;
        *current.borrow_mut() = Some(credentials.clone());
        Ok(credentials)
    }
}

pub struct CloudFormation {
    api: AwsApi,
    region: String,
    identity: Identity,
    guard: Guard,
}

/// A session is renewed this long before it expires.
const RENEW_BEFORE_MS: i64 = 5 * 60_000;

impl CloudFormation {
    pub fn operator(sts: &OperatorSts) -> Self {
        Self {
            api: sts.api.clone(),
            region: sts.region.clone(),
            identity: sts.operator.clone(),
            guard: Rc::new(|| Ok(())),
        }
    }
    /// With credentials that never expire.
    pub fn fixed(api: AwsApi, region: String, credentials: Credentials) -> Self {
        Self {
            api,
            region,
            identity: Identity::Fixed(credentials),
            guard: Rc::new(|| Ok(())),
        }
    }
    pub fn session(
        api: AwsApi,
        region: String,
        provider: CredentialsProvider,
        guard: Guard,
    ) -> Self {
        Self {
            api,
            region,
            identity: Identity::session(provider),
            guard,
        }
    }

    pub fn platform(&self) -> &dyn Platform {
        &*self.api.platform
    }

    pub async fn credentials(&self) -> Result<Credentials> {
        self.identity.credentials(self.platform()).await
    }

    async fn call(&self, action: &str, fields: &[(String, String)]) -> AwsResult<String> {
        (self.guard)()?;
        let credentials = self.credentials().await?;
        let client = Client {
            service: "cloudformation",
            region: &self.region,
            credentials: &credentials,
        };
        let timeout = match self.api.simulator {
            Some(_) => STACK_TIMEOUT_MS,
            None => AMAZON_TIMEOUT_MS,
        };
        self.api
            .query(&client, "2010-05-15", action, fields, timeout)
            .await
    }

    pub async fn create(&self, stack: NewStack<'_>) -> AwsResult<Option<String>> {
        let action = "CreateStack";
        let mut fields = vec![
            ("StackName".to_owned(), stack.name.to_owned()),
            ("TemplateBody".to_owned(), stack.template.to_owned()),
        ];
        for (index, (key, value)) in stack.parameters.into_iter().enumerate() {
            let prefix = format!("Parameters.member.{}", index + 1);
            fields.push((format!("{prefix}.ParameterKey"), key));
            fields.push((format!("{prefix}.ParameterValue"), value));
        }
        let named_iam = "CAPABILITY_NAMED_IAM".to_owned();
        fields.push(("Capabilities.member.1".to_owned(), named_iam));
        for (index, (key, value)) in stack.tags.iter().enumerate() {
            let prefix = format!("Tags.member.{}", index + 1);
            fields.push((format!("{prefix}.Key"), (*key).to_owned()));
            fields.push((format!("{prefix}.Value"), (*value).to_owned()));
        }
        if self.api.simulator.is_none() {
            fields.push(("ClientRequestToken".to_owned(), stack.token.to_owned()));
        }
        let body = self.call(action, &fields).await?;
        result(action, &body, |node| scalar(node, "StackId"))
    }

    pub async fn update(&self, update: StackUpdate<'_>) -> AwsResult<()> {
        let field = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let mut fields = vec![
            field("StackName", update.stack),
            match update.template {
                Some(template) => field("TemplateBody", template),
                None => field("UsePreviousTemplate", "true"),
            },
            field("ClientRequestToken", update.token),
        ];
        let capabilities = ["CAPABILITY_NAMED_IAM", "CAPABILITY_AUTO_EXPAND"];
        for (index, capability) in capabilities.into_iter().enumerate() {
            let name = format!("Capabilities.member.{}", index + 1);
            fields.push((name, capability.to_owned()));
        }
        for (index, (key, value)) in update.parameters.into_iter().enumerate() {
            let prefix = format!("Parameters.member.{}", index + 1);
            fields.push((format!("{prefix}.ParameterKey"), key));
            fields.push(match value {
                Some(value) => (format!("{prefix}.ParameterValue"), value),
                None => (format!("{prefix}.UsePreviousValue"), "true".to_owned()),
            });
        }
        self.call("UpdateStack", &fields).await?;
        Ok(())
    }

    /// The first stack of that name or ID.
    pub async fn describe(&self, stack: &str) -> AwsResult<Option<Stack>> {
        let name = ("StackName".to_owned(), stack.to_owned());
        let (stacks, _) = self.stacks([name]).await?;
        Ok(stacks.into_iter().next())
    }

    /// One page of every stack, and the token of the following page.
    pub async fn list(&self, token: Option<&str>) -> AwsResult<(Vec<Stack>, Option<String>)> {
        let token = token.map(|token| ("NextToken".to_owned(), token.to_owned()));
        self.stacks(token).await
    }

    async fn stacks(
        &self,
        field: impl IntoIterator<Item = (String, String)>,
    ) -> AwsResult<(Vec<Stack>, Option<String>)> {
        let action = "DescribeStacks";
        let fields = field.into_iter().collect::<Vec<_>>();
        let body = self.call(action, &fields).await?;
        let read = |stack: Node<'_, '_>| {
            let pairs = |list: &str, key: &str, value: &str| -> Result<Vec<(String, String)>> {
                members(stack, list)
                    .into_iter()
                    .map(|member| {
                        Ok((
                            scalar(member, key)?.unwrap_or_default(),
                            scalar(member, value)?.unwrap_or_default(),
                        ))
                    })
                    .collect()
            };
            let (Some(name), Some(status)) =
                (scalar(stack, "StackName")?, scalar(stack, "StackStatus")?)
            else {
                fail!("DescribeStacks returned a stack without a name or status.");
            };
            Ok(Stack {
                name,
                id: scalar(stack, "StackId")?,
                status,
                reason: scalar(stack, "StackStatusReason")?,
                outputs: pairs("Outputs", "OutputKey", "OutputValue")?,
                tags: pairs("Tags", "Key", "Value")?,
                parameters: {
                    let named = pairs("Parameters", "ParameterKey", "ParameterValue")?;
                    named.into_iter().map(|(name, _)| name).collect()
                },
                since: match scalar(stack, "DeletionTime")? {
                    Some(at) => parse_date(&at),
                    None => scalar(stack, "CreationTime")?
                        .as_deref()
                        .and_then(parse_date),
                },
            })
        };
        result(action, &body, |node| {
            let stacks = members(node, "Stacks").into_iter().map(read);
            let next = scalar(node, "NextToken")?.filter(|token| !token.is_empty());
            Ok((stacks.collect::<Result<_>>()?, next))
        })
    }

    pub async fn resource(&self, stack: &str, logical_id: &str) -> AwsResult<StackResource> {
        let action = "DescribeStackResource";
        let fields = [
            ("StackName".to_owned(), stack.to_owned()),
            ("LogicalResourceId".to_owned(), logical_id.to_owned()),
        ];
        let body = self.call(action, &fields).await?;
        result(action, &body, |node| {
            let Some(detail) = elements(node, "StackResourceDetail").next() else {
                return Ok(StackResource::default());
            };
            let text = |name| Ok::<_, Fault>(scalar(detail, name)?.unwrap_or_default());
            Ok(StackResource {
                stack_id: text("StackId")?,
                logical_id: text("LogicalResourceId")?,
                physical_id: text("PhysicalResourceId")?,
                resource_type: text("ResourceType")?,
                status: text("ResourceStatus")?,
            })
        })
    }

    pub async fn delete(&self, stack: &str) -> AwsResult<()> {
        let fields = [("StackName".to_owned(), stack.to_owned())];
        self.call("DeleteStack", &fields).await?;
        Ok(())
    }

    /// One page of events, newest first, and the token of the following page.
    pub async fn events(
        &self,
        stack: &str,
        token: Option<&str>,
    ) -> AwsResult<(Vec<StackEvent>, Option<String>)> {
        let action = "DescribeStackEvents";
        let mut fields = vec![("StackName".to_owned(), stack.to_owned())];
        if let Some(token) = token {
            fields.push(("NextToken".to_owned(), token.to_owned()));
        }
        let body = self.call(action, &fields).await?;
        result(action, &body, |node| {
            let events = members(node, "StackEvents")
                .into_iter()
                .map(|event| {
                    let text = |name| Ok::<_, Fault>(scalar(event, name)?.unwrap_or_default());
                    Ok(StackEvent {
                        event_id: scalar(event, "EventId")?,
                        stack_id: scalar(event, "StackId")?,
                        logical_id: text("LogicalResourceId")?,
                        physical_id: scalar(event, "PhysicalResourceId")?,
                        token: scalar(event, "ClientRequestToken")?,
                        resource_type: text("ResourceType")?,
                        status: text("ResourceStatus")?,
                        reason: scalar(event, "ResourceStatusReason")?,
                        timestamp: date(scalar(event, "Timestamp")?, "event timestamp")?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let next = scalar(node, "NextToken")?.filter(|token| !token.is_empty());
            Ok((events, next))
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Command {
    #[serde(default)]
    pub command_id: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub document_name: Option<String>,
    #[serde(default)]
    pub instance_ids: Option<Vec<String>>,
    #[serde(default)]
    pub parameters: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// Seconds.
    #[serde(default)]
    pub requested_date_time: Option<f64>,
}

/// SSM Run Command with one command-role session.
pub struct Ssm {
    pub api: AwsApi,
    pub region: String,
    pub credentials: Credentials,
    pub timeout_ms: u64,
}

impl Ssm {
    async fn call(&self, operation: &str, body: Value) -> AwsResult<Map<String, Value>> {
        let client = Client {
            service: "ssm",
            region: &self.region,
            credentials: &self.credentials,
        };
        let request = Request::post(self.api.url(&client)?, body.to_string())
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonSSM.{operation}"));
        // A command that may have been sent already is looked for, never sent again.
        let (status, body) = match operation {
            "SendCommand" => self.api.signed(&client, request, self.timeout_ms).await?,
            _ => {
                let answer = self.api.repeated(&client, request, self.timeout_ms);
                answer.await.map(|answer| (answer.status, answer.body))?
            }
        };
        let body: Map<String, Value> = serde_json::from_slice(&body)
            .map_err(|_| Fault::internal(format!("{operation} returned invalid JSON.")))?;
        if (200..300).contains(&status) {
            return Ok(body);
        }
        Err(json_error(operation, status, &body))
    }

    pub async fn send_command(&self, input: Value) -> AwsResult<Option<String>> {
        let body = self.call("SendCommand", input).await?;
        let id = body
            .get("Command")
            .and_then(|command| command.get("CommandId"))
            .and_then(Value::as_str);
        Ok(id.filter(|id| !id.is_empty()).map(str::to_owned))
    }

    /// A plain parameter, unless there is none of that name.
    pub async fn parameter(&self, name: &str) -> AwsResult<Option<String>> {
        let body = match self.call("GetParameter", json!({ "Name": name })).await {
            Err(error)
                if error
                    .code
                    .as_deref()
                    .is_some_and(|code| code.ends_with("ParameterNotFound")) =>
            {
                return Ok(None);
            }
            found => found?,
        };
        let value = body
            .get("Parameter")
            .and_then(|found| found["Value"].as_str());
        Ok(value.map(str::to_owned))
    }

    pub async fn invocation_status(
        &self,
        command: &str,
        instance: &str,
    ) -> AwsResult<Option<String>> {
        let input = json!({ "CommandId": command, "InstanceId": instance });
        let body = self.call("GetCommandInvocation", input).await?;
        Ok(body
            .get("Status")
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    /// Commands invoked after `since` (ISO 8601), and the token of the following page.
    pub async fn list_commands(
        &self,
        since: &str,
        token: Option<&str>,
    ) -> AwsResult<(Vec<Command>, Option<String>)> {
        let mut input = json!({
            "Filters": [{ "key": "InvokedAfter", "value": since }],
            "MaxResults": 50,
        });
        if let Some(token) = token {
            input["NextToken"] = token.into();
        }
        let mut body = self.call("ListCommands", input).await?;
        let commands = match body.remove("Commands") {
            None | Some(Value::Null) => Vec::new(),
            Some(commands) => serde_json::from_value(commands)
                .map_err(|_| Fault::internal("ListCommands returned invalid commands."))?,
        };
        let next = body
            .get("NextToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned);
        Ok((commands, next))
    }
}

/// How long an invocation is waited for: ten seconds to prepare the function, ten to run it.
const INVOKE_TIMEOUT_MS: u64 = 25_000;

/// How a function ended.
pub struct Ended {
    pub request_id: String,
    pub failed: bool,
}

/// Lambda with one role session.
pub struct Lambda {
    pub api: AwsApi,
    pub region: String,
    pub credentials: Credentials,
    pub timeout_ms: u64,
}

impl Lambda {
    fn client(&self) -> Client<'_> {
        Client {
            service: "lambda",
            region: &self.region,
            credentials: &self.credentials,
        }
    }
    /// The function's name has only characters that a path may hold as they are.
    fn url(&self, function: &str, what: &str) -> Result<Url> {
        let path = format!("2015-03-31/functions/{function}/{what}");
        let base = self.api.url(&self.client())?;
        base.join(&path)
            .map_err(|_| Fault::internal("The function's address is invalid."))
    }

    /// How long the function may run.
    pub async fn timeout_seconds(&self, function: &str) -> AwsResult<i64> {
        let operation = "GetFunctionConfiguration";
        let request = Request::get(self.url(function, "configuration")?);
        let answer = self
            .api
            .repeated(&self.client(), request, self.timeout_ms)
            .await?;
        let Answer { status, body, .. } = answer;
        let invalid = || Fault::internal(format!("{operation} returned an invalid answer."));
        let body: Map<String, Value> = serde_json::from_slice(&body).map_err(|_| invalid())?;
        if !(200..300).contains(&status) {
            return Err(json_error(operation, status, &body));
        }
        let timeout = body.get("Timeout").and_then(Value::as_i64);
        Ok(timeout.ok_or_else(invalid)?)
    }

    /// Runs the function once and waits until it has ended.
    pub async fn invoke(&self, function: &str, payload: String) -> AwsResult<Ended> {
        let request = Request::post(self.url(function, "invocations")?, payload)
            .header("content-type", "application/json")
            .header("x-amz-invocation-type", "RequestResponse");
        let transport = &*self.api.transport;
        let exchange = async {
            let response = self.api.sign(&self.client(), request)?;
            let response = transport.send(response).await?;
            let header = |name| response.header_value(name).map(str::to_owned);
            let request_id = header("x-amzn-requestid").unwrap_or_default();
            let failed = header("x-amz-function-error").is_some();
            let status = response.status;
            Ok((
                status,
                Ended { request_id, failed },
                response.read(RESPONSE_LIMIT).await?,
            ))
        };
        let (status, ended, body) = within(transport, INVOKE_TIMEOUT_MS, exchange).await?;
        if (200..300).contains(&status) {
            return Ok(ended);
        }
        let body = serde_json::from_slice(&body).unwrap_or_default();
        // Only a refusal is certain that the function did not run.
        Err(AwsError {
            refused: (400..500).contains(&status),
            ..json_error("Invoke", status, &body)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_name_fits_and_keeps_what_is_unique() {
        let name = session_name("tc-0123456789-", "c0a8012e-of-one-problem-1");
        assert_eq!(name, "tc-0123456789-c0a8012e-of-one-problem-1");
        let target = format!("{}-01jabcdefghjkmnpqrstvwxyz0", "a".repeat(32));
        let name = session_name("tc-0123456789-", &target);
        assert_eq!(name.len(), 64);
        assert!(
            name.starts_with("tc-0123456789-") && name.ends_with("-01jabcdefghjkmnpqrstvwxyz0")
        );
    }

    #[test]
    fn a_response_of_another_shape_is_an_error() {
        let read = |body: &str| result("AssumeRole", body, |node| scalar(node, "Account"));
        assert!(read("<html></html>").is_err());
        assert!(read("not xml").is_err());
        assert!(read("<AssumeRoleResponse></AssumeRoleResponse>").is_err());
        assert!(
            read("<AssumeRoleResponse><AssumeRoleResult><Account>1</Account><Account>2</Account></AssumeRoleResult></AssumeRoleResponse>")
                .is_err()
        );
        let error = xml_error(
            "CreateStack",
            400,
            "<ErrorResponse xmlns=\"x\"><Error><Type>Sender</Type><Code>ValidationError</Code><Message>a &lt;b&gt; does not exist</Message></Error></ErrorResponse>",
        );
        assert_eq!(error.code.as_deref(), Some("ValidationError"));
        assert!(error.does_not_exist());
        assert_eq!(error.fault.to_string(), "a <b> does not exist");
        assert_eq!(
            xml_error("CreateStack", 502, "<html/>").fault.to_string(),
            "CreateStack failed (HTTP 502)."
        );
    }
}
