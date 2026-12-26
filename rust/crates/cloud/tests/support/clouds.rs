//! Google Cloud, Azure and Sakura Cloud as far as this host can tell: each asks for its own
//! credentials, and moves a deployment one step on every look at it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::future::LocalBoxFuture;
use serde_json::{Value, json};
use tempfile::TempDir;
use tenkacloud_catalog::Snapshot;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, Transport};
use url::form_urlencoded;

use super::simulator::{REGION, Simulator};

pub const AUDIENCE: &str =
    "//iam.googleapis.com/projects/1/locations/global/workloadIdentityPools/tc/providers/aws";
pub const ACCOUNT: &str = "deployer@red-project.iam.gserviceaccount.com";
/// The name of the identity that belongs to the organization of these tests.
pub const GOOGLE: &str = "tc-of-acme";
const PROJECT: &str = "projects/red-project/locations/asia-northeast1/deployments";
const GROUP: &str = "/subscriptions/sub-1/resourceGroups/red-group";
const APPRUN: &str = "/cloud/api/apprun/1.0/apprun/api";

/// What a team registers for each cloud.
pub fn connection(provider: &str) -> Value {
    match provider {
        "gcp" => json!({
            "wifAudience": AUDIENCE, "serviceAccountEmail": ACCOUNT, "projectId": "red-project",
            "location": "asia-northeast1", "artifactBucket": "red-bucket",
        }),
        "azure" => json!({
            "azureTenantId": "tenant-1", "clientId": "client", "clientSecret": "azure secret&",
            "subscriptionId": "sub-1", "resourceGroup": "red-group",
        }),
        _ => json!({ "accessToken": "sakura-key", "accessTokenSecret": "sakura-secret" }),
    }
}

/// A deployment of any provider, and where it is.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// It was asked for, and appears after this many more looks.
    Coming(u8),
    /// It is ready after this many more looks.
    Working(u8),
    Ready,
    Failed,
    /// It is gone after this many more looks.
    Deleting(u8),
}

#[derive(Debug, Clone)]
pub struct Made {
    pub provider: &'static str,
    pub name: String,
    pub state: State,
    /// What it was made of, as its provider was told.
    pub body: Value,
}

#[derive(Debug, Clone)]
pub struct Sent {
    pub method: &'static str,
    /// Without the query.
    pub address: String,
    pub query: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub struct Clouds {
    /// Whatever is meant for AWS.
    simulator: Rc<Simulator>,
    platform: Rc<dyn Platform>,
    pub made: RefCell<Vec<Made>>,
    pub sent: RefCell<Vec<Sent>>,
    pub bucket: RefCell<BTreeMap<String, Vec<u8>>>,
    /// The names of the operator's identities that the service account in Google Cloud trusts.
    pub trusted: RefCell<Vec<String>>,
    /// Whether this account of Sakura Cloud ever used AppRun.
    pub apprun: Cell<bool>,
    /// The provider whose deployments fail.
    pub fails: Cell<&'static str>,
    /// The provider whose answer to the next creation gets lost.
    pub loses: Cell<&'static str>,
    /// The provider where it takes a while until anybody sees what was asked for.
    pub delays: Cell<&'static str>,
    /// Whether the outputs of a deployment in Google Cloud can be read.
    pub withholds: Cell<bool>,
    /// The provider that answers nobody.
    pub silent: Cell<&'static str>,
    /// Whether the secret of the Azure connection is no longer valid.
    pub expired: Cell<bool>,
    /// How many of the next requests stay unanswered.
    pub unanswered: Cell<u8>,
}

fn answer(status: u16, body: &Value) -> Response {
    Response::new(status, body.to_string())
}

fn refused(status: u16, code: &str) -> Response {
    // What a provider says about a refusal can repeat what it was sent.
    let error = json!({ "code": code, "message": "secret-credential" });
    answer(status, &json!({ "error": error }))
}

fn host_of(request: &Request) -> &str {
    request.url.host_str().unwrap_or_default()
}

impl Clouds {
    pub fn new(simulator: Rc<Simulator>, platform: Rc<dyn Platform>) -> Rc<Self> {
        Rc::new(Self {
            simulator,
            platform,
            made: RefCell::default(),
            sent: RefCell::default(),
            bucket: RefCell::default(),
            trusted: RefCell::new(vec![GOOGLE.to_owned()]),
            apprun: Cell::new(false),
            fails: Cell::new(""),
            loses: Cell::new(""),
            delays: Cell::new(""),
            withholds: Cell::new(false),
            silent: Cell::new(""),
            expired: Cell::new(false),
            unanswered: Cell::new(0),
        })
    }

    pub fn deployment(&self, provider: &str) -> Made {
        let made = self.made.borrow();
        let mut own = made.iter().filter(|made| made.provider == provider);
        own.next_back().unwrap().clone()
    }
    /// How often a provider was asked to make something.
    pub fn count(&self, provider: &str) -> usize {
        let made = self.made.borrow();
        made.iter().filter(|made| made.provider == provider).count()
    }
    pub fn edit(&self, provider: &str, state: State) {
        let mut made = self.made.borrow_mut();
        let own = made.iter_mut().filter(|made| made.provider == provider);
        own.for_each(|made| made.state = state.clone());
    }
    pub fn requests(&self, method: &str, part: &str) -> Vec<Sent> {
        let sent = self.sent.borrow();
        let found = sent
            .iter()
            .filter(|sent| sent.method == method && sent.address.contains(part));
        found.cloned().collect()
    }

    /// Whether anything of the exercise is left in any of them.
    pub fn is_empty(&self) -> bool {
        self.made.borrow().is_empty()
    }

    fn make(&self, provider: &'static str, name: &str, body: Value) {
        self.made.borrow_mut().push(Made {
            provider,
            name: name.to_owned(),
            state: match self.delays.get() == provider {
                true => State::Coming(2),
                false => State::Working(2),
            },
            body,
        });
    }

    /// Lets time pass for one deployment, and then says where it is.
    fn look(&self, provider: &str, name: &str) -> Option<Made> {
        let mut made = self.made.borrow_mut();
        let own = |made: &Made| made.provider == provider && made.name == name;
        let index = made.iter().position(own)?;
        let state = match made[index].state.clone() {
            State::Coming(left) if left > 0 => {
                made[index].state = State::Coming(left - 1);
                return None;
            }
            State::Coming(_) => State::Working(2),
            State::Working(0) if self.fails.get() == provider => State::Failed,
            State::Working(0) => State::Ready,
            State::Working(left) => State::Working(left - 1),
            State::Deleting(0) => {
                made.remove(index);
                return None;
            }
            State::Deleting(left) => State::Deleting(left - 1),
            settled => settled,
        };
        made[index].state = state;
        Some(made[index].clone())
    }

    fn delete(&self, provider: &str, name: &str) -> bool {
        let mut made = self.made.borrow_mut();
        let mut own = made
            .iter_mut()
            .filter(|made| made.provider == provider && made.name == name);
        let Some(own) = own.next() else {
            return false;
        };
        assert!(
            !matches!(own.state, State::Working(_)),
            "{name} cannot be deleted while it is being made"
        );
        own.state = State::Deleting(1);
        true
    }

    /// Exchanges the operator's signed identity for a token of the team's service account.
    fn identity(&self, request: &Request, body: &Value) -> Response {
        if host_of(request) == "iamcredentials.googleapis.com" {
            assert!(request.url.path().contains(ACCOUNT));
            let bearer = request.header_value("authorization").unwrap_or_default();
            let trusted = self.trusted.borrow();
            return match trusted
                .iter()
                .any(|name| bearer == format!("Bearer federated {name}"))
            {
                true => answer(200, &json!({ "accessToken": "google-token" })),
                false => refused(403, "PERMISSION_DENIED"),
            };
        }
        assert_eq!(body["audience"], AUDIENCE);
        let subject = body["subjectToken"].as_str().unwrap();
        let subject = form_urlencoded::parse(format!("it={subject}").as_bytes())
            .next()
            .map(|(_, value)| value.into_owned());
        let subject: Value = serde_json::from_str(&subject.unwrap()).unwrap();
        assert_eq!(
            subject["url"],
            format!(
                "https://sts.{REGION}.amazonaws.com/?Action=GetCallerIdentity&Version=2011-06-15"
            )
        );
        let headers = subject["headers"].as_array().unwrap();
        let header = |name: &str| {
            let found = headers.iter().find(|header| header["key"] == name);
            found.unwrap()["value"].as_str().unwrap()
        };
        assert_eq!(header("x-goog-cloud-target-resource"), AUDIENCE);
        assert_eq!(header("host"), format!("sts.{REGION}.amazonaws.com"));
        assert_eq!(header("x-amz-security-token"), "federated-token");
        let authorization = header("Authorization");
        let signed =
            "SignedHeaders=host;x-amz-date;x-amz-security-token;x-goog-cloud-target-resource,";
        assert!(authorization.contains(signed), "{authorization}");
        let bearer = authorization.split("Credential=").nth(1).unwrap();
        let name = bearer.split('/').next().unwrap();
        let federated = format!("federated {name}");
        answer(200, &json!({ "access_token": federated }))
    }

    fn google(&self, request: &Request, sent: &Sent, body: &Value) -> Response {
        if request.header_value("authorization") != Some("Bearer google-token") {
            return refused(401, "UNAUTHENTICATED");
        }
        let path = request.url.path();
        if host_of(request) == "storage.googleapis.com" {
            let mut bucket = self.bucket.borrow_mut();
            if request.method == "GET" {
                return answer(200, &json!({ "generation": "77" }));
            }
            assert_eq!(path, "/upload/storage/v1/b/red-bucket/o");
            assert_eq!(sent.query["ifGenerationMatch"], "0");
            let stored = bucket.insert(sent.query["name"].clone(), sent.body.clone());
            return match stored {
                Some(_) => refused(412, "conditionNotMet"),
                None => answer(200, &json!({ "generation": "77" })),
            };
        }
        let path = path.strip_prefix("/v1/").unwrap();
        if request.method == "POST" {
            assert_eq!(path, PROJECT);
            let name = &sent.query["deploymentId"];
            if self.made.borrow().iter().any(|made| made.name == *name) {
                return refused(409, "ALREADY_EXISTS");
            }
            self.make("gcp", name, body.clone());
            return answer(200, &json!({ "name": "operation" }));
        }
        let name = path.strip_prefix(PROJECT).unwrap().trim_start_matches('/');
        let (name, revision) = name.split_once("/revisions/").unwrap_or((name, ""));
        if !revision.is_empty() {
            if self.withholds.get() {
                return refused(403, "PERMISSION_DENIED");
            }
            let outputs = json!({
                "GcpHelloUrl": { "value": "https://hello.gcp.example/" },
                "AdminPassword": { "value": "TC{gcp-admin}", "sensitive": true },
                "Regions": { "value": ["asia-northeast1"] },
            });
            return answer(200, &json!({ "applyResults": { "outputs": outputs } }));
        }
        if request.method == "DELETE" {
            assert_eq!(sent.query["force"], "true");
            assert_eq!(sent.query["deletePolicy"], "DELETE");
            return match self.delete("gcp", name) {
                true => answer(200, &json!({ "name": "operation" })),
                false => refused(404, "NOT_FOUND"),
            };
        }
        let Some(made) = self.look("gcp", name) else {
            return refused(404, "NOT_FOUND");
        };
        let state = match made.state {
            State::Coming(_) | State::Working(_) => "CREATING",
            State::Ready => "ACTIVE",
            State::Failed => "FAILED",
            State::Deleting(_) => "DELETING",
        };
        answer(
            200,
            &json!({
                "state": state, "labels": made.body["labels"],
                "stateDetail": "Cloud Run API is\n disabled",
                "latestRevision": format!("{PROJECT}/{name}/revisions/r-0"),
            }),
        )
    }

    fn azure(&self, request: &Request, sent: &Sent, body: &Value) -> Response {
        if host_of(request) == "login.microsoftonline.com" {
            assert_eq!(request.url.path(), "/tenant-1/oauth2/v2.0/token");
            if self.expired.get() {
                return answer(401, &json!({ "error": "invalid_client" }));
            }
            let form: BTreeMap<_, _> = form_urlencoded::parse(&request.body).collect();
            assert_eq!(form["client_secret"], "azure secret&");
            assert_eq!(form["scope"], "https://management.azure.com/.default");
            let token = json!({ "access_token": "azure-token", "expires_in": 3599 });
            return answer(200, &token);
        }
        if request.header_value("authorization") != Some("Bearer azure-token") {
            return refused(401, "AuthenticationFailed");
        }
        assert_eq!(sent.query["api-version"], "2024-03-01");
        let stacks = format!("{GROUP}/providers/Microsoft.Resources/deploymentStacks/");
        let name = request.url.path().strip_prefix(&stacks).unwrap();
        match request.method {
            "PUT" => {
                self.make("azure", name, body.clone());
                return answer(201, body);
            }
            "DELETE" => {
                for kind in ["Resources", "ResourceGroups", "ManagementGroups"] {
                    assert_eq!(sent.query[&format!("unmanageAction.{kind}")], "delete");
                }
                return match self.delete("azure", name) {
                    true => answer(202, &Value::Null),
                    false => answer(204, &Value::Null),
                };
            }
            _ => {}
        }
        let Some(made) = self.look("azure", name) else {
            return refused(404, "DeploymentStackNotFound");
        };
        let state = match made.state {
            State::Coming(_) | State::Working(_) => "deploying",
            State::Ready => "succeeded",
            State::Failed => "failed",
            State::Deleting(_) => "deleting",
        };
        let error = json!({
            "code": "DeploymentStackDeploymentFailed", "message": "See the details.",
            "details": [{ "code": "QuotaExceeded", "message": "No cores are left." }],
        });
        answer(
            200,
            &json!({
                "tags": made.body["tags"],
                "properties": {
                    "provisioningState": state,
                    "error": if made.state == State::Failed { error } else { Value::Null },
                    "outputs": {
                        "AzureHelloUrl": { "type": "String", "value": "https://hello.azure.example" },
                        "FlagValue": { "type": "String", "value": format!("TC{{{name}}}") },
                        "Replicas": { "type": "Int", "value": 2 },
                        "Connection": { "type": "SecureString" },
                    },
                },
            }),
        )
    }

    fn sakura(&self, request: &Request, body: &Value) -> Response {
        let key = |name: &str| {
            let key = STANDARD.encode(format!("{name}:sakura-secret"));
            request.header_value("authorization") == Some(&*format!("Basic {key}"))
        };
        let path = request.url.path().strip_prefix(APPRUN).unwrap();
        let elsewhere = key("elsewhere-key");
        if !elsewhere && !key("sakura-key") && !key("second-key") {
            return refused(401, "unauthorized");
        }
        let known = !elsewhere && self.apprun.get();
        match (request.method, path) {
            ("POST", "/user") => {
                self.apprun.set(true);
                return answer(201, &Value::Null);
            }
            ("GET", "/user") if known => return answer(200, &json!({ "id": 1 })),
            ("GET", "/user") => return refused(404, "not_found"),
            _ if !known => return refused(403, "forbidden"),
            _ => {}
        }
        if (request.method, path) == ("POST", "/applications") {
            self.make("sakura", body["name"].as_str().unwrap(), body.clone());
            return answer(201, &json!({ "id": "app-1" }));
        }
        if path == "/applications" {
            let names: Vec<String> = {
                let made = self.made.borrow();
                let own = made.iter().filter(|made| made.provider == "sakura");
                own.map(|made| made.name.clone()).collect()
            };
            let data = names.iter().filter_map(|name| {
                let status = match self.look("sakura", name)?.state {
                    State::Ready | State::Deleting(_) => "Healthy",
                    State::Failed => "UnHealthy",
                    State::Coming(_) | State::Working(_) => "Deploying",
                };
                let url = "https://hello.sakura.example";
                Some(json!({ "id": name, "name": name, "status": status, "public_url": url }))
            });
            let data: Vec<Value> = data.collect();
            return answer(200, &json!({ "data": data }));
        }
        let id = path.strip_prefix("/applications/").unwrap();
        if let Some(id) = id.strip_suffix("/status") {
            assert!(self.made.borrow().iter().any(|made| made.name == id));
            return answer(200, &json!({ "message": "The image was not found." }));
        }
        assert_eq!(request.method, "DELETE");
        match self.delete("sakura", id) {
            true => answer(204, &Value::Null),
            false => refused(404, "not_found"),
        }
    }
}

#[async_trait(?Send)]
impl Transport for Clouds {
    async fn send(&self, request: Request) -> Result<Response> {
        let host = host_of(&request).to_owned();
        if host.ends_with(".amazonaws.com") {
            return self.simulator.send(request).await;
        }
        let query = request.url.query_pairs().into_owned().collect();
        let address = format!("https://{host}{}", request.url.path());
        let sent = Sent {
            method: request.method,
            address,
            query,
            body: request.body.clone(),
        };
        self.sent.borrow_mut().push(sent.clone());
        let body = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let provider = match host.as_str() {
            "secure.sakura.ad.jp" => "sakura",
            "login.microsoftonline.com" | "management.azure.com" => "azure",
            _ => "gcp",
        };
        let unanswered = self.unanswered.get();
        self.unanswered.set(unanswered.saturating_sub(1));
        if self.silent.get() == provider || unanswered > 0 {
            return Err(Fault::internal("The connection was reset."));
        }
        let before = self.count(provider);
        let answer = match host.as_str() {
            "sts.googleapis.com" | "iamcredentials.googleapis.com" => {
                self.identity(&request, &body)
            }
            "config.googleapis.com" | "storage.googleapis.com" => {
                self.google(&request, &sent, &body)
            }
            "login.microsoftonline.com" | "management.azure.com" => {
                self.azure(&request, &sent, &body)
            }
            "secure.sakura.ad.jp" => self.sakura(&request, &body),
            unknown => panic!("nothing is asked of {unknown}"),
        };
        if self.loses.get() == provider && self.count(provider) > before {
            self.loses.set("");
            // The trouble is not over with this one.
            self.unanswered.set(2);
            return Err(Fault::internal("The connection was reset."));
        }
        Ok(answer)
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.simulator.elapsed(milliseconds)
    }
}

/// Problems for these clouds: the sample of the real catalog, and some that only these tests have.
static CATALOG: LazyLock<(TempDir, PathBuf)> = LazyLock::new(|| {
    let owned = tempfile::tempdir().unwrap();
    let digest = "c".repeat(64);
    let root = owned.path().join("catalog-store/snapshots").join(digest);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scripts/problem-pack/test/fixtures/ci-catalog/current/challenges");
    let fixture = |name: &str| fs::read(fixtures.join(name)).unwrap();
    let write = |name: &str, content: &[u8]| {
        let path = root.join("challenges").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    let template = json!({
        "$schema": "https://schema.management.azure.com/schemas/2019-04-01/deploymentTemplate.json#",
        "contentVersion": "1.0.0.0", "resources": [],
    });
    let template = template.to_string();
    let application = json!({
        "name": "hello", "port": 8080,
        "components": [{
            "name": "hello", "env": [
                { "key": "GREETING", "value": "hi" }, { "key": "TENKACLOUD_TEAM", "value": "none" },
            ],
        }],
    });
    let application = application.to_string();

    let sample = String::from_utf8(fixture("hello-multicloud/metadata.json.fixture")).unwrap();
    // Nobody here has the compiler of Azure's own language.
    let sample = sample.replace("azure/main.bicep", "azure/main.json");
    write("hello-multicloud/metadata.json", sample.as_bytes());
    let stack = fixture("hello-multicloud/template.yaml.fixture");
    write("hello-multicloud/template.yaml", &stack);
    write("hello-multicloud/gcp/terraform/main.tf", b"# hello\n");
    write("hello-multicloud/azure/main.json", template.as_bytes());
    write(
        "hello-multicloud/sakura/application.json",
        application.as_bytes(),
    );

    let plain: Value =
        serde_json::from_slice(&fixture("hello-world/metadata.json.fixture")).unwrap();
    let problem = |id: &str, runtime: Value, scoring: Option<Value>| {
        let mut metadata = plain.clone();
        metadata["id"] = id.into();
        metadata["runtime"] = runtime;
        let members = metadata.as_object_mut().unwrap();
        members
            .retain(|key, _| !["cfnTemplate", "cfnParameters", "skillEvidence"].contains(&&**key));
        if let Some(scoring) = scoring {
            members.insert("scoring".into(), scoring);
        }
        write(
            &format!("{id}/metadata.json"),
            metadata.to_string().as_bytes(),
        );
        write(&format!("{id}/main.json"), template.as_bytes());
        write(&format!("{id}/application.json"), application.as_bytes());
        write(
            &format!("{id}/main.bicep"),
            b"module network 'br:registry.example.invalid/network:1' = { name: 'network' }\n",
        );
    };
    let mut flag = plain["scoring"].clone();
    flag["flagOutputKey"] = "FlagValue".into();
    let azure = json!({ "provider": "azure", "engine": "bicep", "entry": "main.json" });
    problem("hello-azure", azure, Some(flag));
    let probe = |target: &str, output: &str| json!({ "targetId": target, "probe": "https", "outputKey": output });
    let relay = json!({
        "kind": "composite",
        "targets": [
            {
                "id": "front", "provider": "sakura", "engine": "apprun", "entry": "application.json",
                "dependsOn": ["back"],
                "inputs": { "UPSTREAM": { "fromTarget": "back", "output": "AzureHelloUrl" } },
            },
            {
                "id": "back", "provider": "azure", "engine": "bicep", "entry": "main.json",
                "outputs": { "AzureHelloUrl": { "sensitivity": "public" } },
            },
        ],
    });
    let both = json!({
        "kind": "composite-probe", "success": "all", "pointsAllOk": 30,
        "targets": [probe("front", "BaseUrl"), probe("back", "AzureHelloUrl")],
    });
    problem("relay", relay.clone(), Some(both));
    let hub = json!({
        "kind": "composite",
        "targets": [
            { "id": "hub", "provider": "aws", "engine": "cloudformation", "entry": "aws/hub.yaml" },
            { "id": "edge", "provider": "azure", "engine": "bicep", "entry": "main.json" },
        ],
    });
    let one = json!({
        "kind": "composite-probe", "success": "all", "pointsAllOk": 30,
        "targets": [probe("edge", "AzureHelloUrl")],
    });
    problem("hub", hub, Some(one));
    write(
        "hub/aws/hub.yaml",
        b"Parameters: { NamePrefix: { Type: String } }\nResources: { Topic: { Type: AWS::SNS::Topic } }\n",
    );
    // What no host can score or deploy.
    problem("relay-flag", relay, None);
    let source = json!({ "provider": "azure", "engine": "bicep", "entry": "main.bicep" });
    problem("needs-registry", source, None);
    let outside = json!({ "provider": "sakura", "engine": "apprun", "entry": "../hello-azure/application.json" });
    problem("outside", outside, None);
    (owned, root)
});

pub fn snapshot() -> Snapshot {
    let directory = CATALOG.1.clone();
    Snapshot {
        problem_root: directory.clone(),
        directory,
        ..super::snapshot()
    }
}
