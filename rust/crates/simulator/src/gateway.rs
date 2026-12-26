//! API Gateway: REST APIs of stacks, each of whose methods hands its requests to a function.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::js::{same_digest, sha256_hex};
use tenkacloud_https::message::{Request, Response};
use tenkacloud_python::{MESSAGE_BYTES, Outcome};

use crate::access::{ACCOUNT, Call, REGIONS};
use crate::refusal::{Answer, Refusal, refuse};
use crate::resources::{Declared, Kind, Planned, Resource};
use crate::store::Documents;
use crate::{Invocation, Next, json_response, lambda};

pub(crate) const SERVICE: &str = "apigateway.amazonaws.com";
/// The address of a deployed page, for whoever knows the operator token.
pub(crate) const PATH: &str = "/_simulator/providers/aws/_execute-api/";
const METHODS: [&str; 8] = [
    "ANY", "DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT",
];

/// The function that answers a method, by its name.
type Methods = BTreeMap<String, String>;

#[derive(Serialize, Deserialize)]
struct Api {
    name: String,
    /// The resource `/`, the only one here.
    root: String,
    methods: Methods,
    /// Every deployment keeps the methods as they were.
    deployments: BTreeMap<String, Methods>,
    /// The deployment that a stage serves.
    stages: BTreeMap<String, String>,
}

macro_rules! invalid {
    ($($message:tt)+) => { refuse!(400, "BadRequestException", $($message)+) };
}

fn key(region: &str, id: &str) -> String {
    format!("api/{region}/{id}")
}

fn find(documents: &Documents<'_>, region: &str, id: &str) -> Answer<Api> {
    match documents.get(&key(region, id))? {
        Some(api) => Ok(api),
        None => refuse!(
            404,
            "NotFoundException",
            "Invalid API identifier specified {id}"
        ),
    }
}

fn text<'a>(properties: &'a Map<String, Value>, name: &str) -> &'a str {
    let text = properties.get(name).and_then(Value::as_str);
    text.unwrap_or_default()
}

/// An ID that nobody can guess, because the one of the stack is random.
fn id(declared: &Declared<'_>, what: &str) -> String {
    let unique = format!("{}\0{}\0{what}", declared.stack_id, declared.logical);
    sha256_hex(unique)[..10].to_owned()
}

fn arn(region: &str, path: &str) -> String {
    format!("arn:aws:apigateway:{region}::/restapis{path}")
}

fn action(name: &str, on: String) -> (String, String) {
    (format!("apigateway:{name}"), on)
}

pub(crate) struct Apis;

impl Kind for Apis {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&["Name", "Description", "EndpointConfiguration"])?;
        let name = declared.text("Name")?.unwrap_or_default();
        if !(1..=1024).contains(&name.len()) {
            invalid!("An API needs a Name.");
        }
        declared.text("Description")?;
        let endpoint = declared.properties.get("EndpointConfiguration");
        if endpoint.is_some_and(|endpoint| *endpoint != json!({ "Types": ["REGIONAL"] })) {
            invalid!("This Simulator has only APIs of the type REGIONAL.");
        }
        Ok(Planned::new(&id(declared, "api")).attribute("RootResourceId", id(declared, "root")))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        vec![if deleting {
            let api = format!("/{}", resource.physical);
            action("DELETE", arn(region, &api))
        } else {
            action("POST", arn(region, ""))
        }]
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let Some(root) = resource.attributes.get("RootResourceId") else {
            invalid!("The API has no resource.");
        };
        let api = Api {
            name: text(&resource.properties, "Name").to_owned(),
            root: root.clone(),
            methods: BTreeMap::new(),
            deployments: BTreeMap::new(),
            stages: BTreeMap::new(),
        };
        documents.put(key(call.region, &resource.physical), &api)
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        documents.remove(&key(call.region, &resource.physical));
        Ok(())
    }
}

/// Changes the API that a resource belongs to. Nothing is left to do once the API is gone.
fn change(
    call: &Call<'_>,
    resource: &Resource,
    documents: &mut Documents<'_>,
    change: impl FnOnce(&mut Api) -> Answer<()>,
) -> Answer<()> {
    let id = text(&resource.properties, "RestApiId");
    let mut api = find(documents, call.region, id)?;
    change(&mut api)?;
    documents.put(key(call.region, id), &api)
}

fn change_left(
    call: &Call<'_>,
    resource: &Resource,
    documents: &mut Documents<'_>,
    remove: impl FnOnce(&mut Api),
) -> Answer<()> {
    let id = text(&resource.properties, "RestApiId");
    let Some(mut api) = documents.get::<Api>(&key(call.region, id))? else {
        return Ok(());
    };
    remove(&mut api);
    documents.put(key(call.region, id), &api)
}

pub(crate) struct ApiMethods;

/// The function that an integration calls.
fn integrated<'a>(region: &str, properties: &'a Map<String, Value>) -> Answer<&'a str> {
    let integration = properties.get("Integration").and_then(Value::as_object);
    let known = ["Type", "IntegrationHttpMethod", "Uri"];
    let integration = integration.filter(|integration| {
        integration.len() == known.len() && known.iter().all(|name| integration.contains_key(*name))
    });
    let function = integration.and_then(|integration| {
        let kind = (
            text(integration, "Type"),
            text(integration, "IntegrationHttpMethod"),
        );
        let uri = text(integration, "Uri").strip_prefix(&format!(
            "arn:aws:apigateway:{region}:lambda:path/2015-03-31/functions/arn:aws:lambda:{region}:{ACCOUNT}:function:"
        ))?;
        let name = uri.strip_suffix("/invocations")?;
        (kind == ("AWS_PROXY", "POST") && !name.contains(['/', ':'])).then_some(name)
    });
    match function {
        Some(function) => Ok(function),
        None => invalid!(
            "This Simulator has only integrations of the type AWS_PROXY with a function of this account and region."
        ),
    }
}

impl Kind for ApiMethods {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&[
            "RestApiId",
            "ResourceId",
            "HttpMethod",
            "AuthorizationType",
            "Integration",
        ])?;
        let method = declared.text("HttpMethod")?.unwrap_or_default();
        if !METHODS.contains(&method) {
            invalid!("{method} is not a method of HTTP.");
        }
        if declared.text("AuthorizationType")? != Some("NONE") {
            invalid!("This Simulator has only methods with the AuthorizationType NONE.");
        }
        integrated(declared.region, declared.properties)?;
        let api = declared.text("RestApiId")?.unwrap_or_default();
        let resource = declared.text("ResourceId")?.unwrap_or_default();
        Ok(Planned::new(&format!("{api}|{resource}|{method}")))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let text = |name| text(&resource.properties, name);
        let method = format!(
            "/{}/resources/{}/methods/{}",
            text("RestApiId"),
            text("ResourceId"),
            text("HttpMethod")
        );
        if deleting {
            return vec![action("DELETE", arn(region, &method))];
        }
        let integration = arn(region, &format!("{method}/integration"));
        vec![
            action("PUT", arn(region, &method)),
            action("PUT", integration),
        ]
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let function = integrated(call.region, &resource.properties)?.to_owned();
        change(call, resource, documents, |api| {
            if api.root != text(&resource.properties, "ResourceId") {
                invalid!("This Simulator has only the root resource of an API.");
            }
            let method = text(&resource.properties, "HttpMethod").to_owned();
            if api.methods.insert(method, function).is_some() {
                refuse!(
                    409,
                    "ConflictException",
                    "Method already exists for this resource"
                );
            }
            Ok(())
        })
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        change_left(call, resource, documents, |api| {
            api.methods.remove(text(&resource.properties, "HttpMethod"));
        })
    }
}

pub(crate) struct Deployments;

impl Kind for Deployments {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&["RestApiId", "Description"])?;
        declared.text("RestApiId")?;
        declared.text("Description")?;
        Ok(Planned::new(&id(declared, "deployment")))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let deployments = format!("/{}/deployments", text(&resource.properties, "RestApiId"));
        vec![if deleting {
            let one = format!("{deployments}/{}", resource.physical);
            action("DELETE", arn(region, &one))
        } else {
            action("POST", arn(region, &deployments))
        }]
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        change(call, resource, documents, |api| {
            if api.methods.is_empty() {
                invalid!("The REST API doesn't contain any methods");
            }
            let methods = api.methods.clone();
            api.deployments.insert(resource.physical.clone(), methods);
            Ok(())
        })
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        change_left(call, resource, documents, |api| {
            api.deployments.remove(&resource.physical);
        })
    }
}

pub(crate) struct Stages;

impl Kind for Stages {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&["RestApiId", "DeploymentId", "StageName", "Description"])?;
        for name in ["RestApiId", "DeploymentId", "Description"] {
            declared.text(name)?;
        }
        let name = declared.text("StageName")?.unwrap_or_default();
        let known = |byte: u8| byte.is_ascii_alphanumeric() || b"_-".contains(&byte);
        if !(1..=128).contains(&name.len()) || !name.bytes().all(known) {
            invalid!("The StageName has 1 to 128 letters, digits, _ or -.");
        }
        Ok(Planned::new(name))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let stages = format!("/{}/stages", text(&resource.properties, "RestApiId"));
        vec![if deleting {
            let one = format!("{stages}/{}", resource.physical);
            action("DELETE", arn(region, &one))
        } else {
            action("POST", arn(region, &stages))
        }]
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        change(call, resource, documents, |api| {
            let deployment = text(&resource.properties, "DeploymentId");
            if !api.deployments.contains_key(deployment) {
                invalid!("Deployment id does not exist");
            }
            let stage = resource.physical.clone();
            if api.stages.insert(stage, deployment.to_owned()).is_some() {
                refuse!(409, "ConflictException", "Stage already exists");
            }
            Ok(())
        })
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        change_left(call, resource, documents, |api| {
            api.stages.remove(&resource.physical);
        })
    }
}

pub(crate) fn refused(refusal: &Refusal) -> Response {
    let message = json!({ "message": refusal.message });
    guarded(json_response(refusal.status, "application/json", &message))
}

/// Nothing that a function returns may act on the origin of the console, which this one is.
fn guarded(response: Response) -> Response {
    response
        .header(
            "content-disposition",
            "attachment; filename=\"response.bin\"",
        )
        .header("content-security-policy", "sandbox; default-src 'none'")
        .header("x-content-type-options", "nosniff")
        .header("cache-control", "no-store")
}

fn broken(cause: impl Into<String>) -> Refusal {
    Refusal {
        cause: Some(cause.into()),
        ..Refusal::new(502, "BadGatewayException", "Internal server error")
    }
}

/// `path` is what comes after [`PATH`]: a region, an API, a stage and the path in it.
pub(crate) fn answer(
    request: &Request,
    path: &str,
    documents: &Documents<'_>,
    operator_token: &str,
    number: &str,
) -> Answer<Next> {
    let token = request.header_value("x-simulator-token");
    if !same_digest(token.unwrap_or_default(), operator_token) {
        refuse!(401, "AccessDenied", "Only the operator may ask this.");
    }
    // As API Gateway answers for everything that is not there.
    let missing = || Refusal::new(403, "ForbiddenException", "Missing Authentication Token");
    let mut parts = path.splitn(4, '/');
    let mut next = || parts.next().unwrap_or_default();
    let (region, id, stage, below) = (next(), next(), next(), next());
    if !REGIONS.contains(&region) || !below.is_empty() {
        return Err(missing());
    }
    let api = documents.get::<Api>(&key(region, id))?;
    let api = api.ok_or_else(|| Refusal::new(403, "ForbiddenException", "Forbidden"))?;
    let methods = api.stages.get(stage);
    let methods = methods.and_then(|deployment| api.deployments.get(deployment));
    let methods = methods.ok_or_else(|| Refusal::new(403, "ForbiddenException", "Forbidden"))?;
    let name = methods.get(request.method).or_else(|| methods.get("ANY"));
    let name = name.ok_or_else(missing)?;
    let function = documents.get::<lambda::Function>(&lambda::key(region, name))?;
    let source = format!(
        "arn:aws:execute-api:{region}:{ACCOUNT}:{id}/{stage}/{}/",
        request.method
    );
    let Some(function) = function.filter(|function| function.lets(SERVICE, &source)) else {
        return Err(broken(format!(
            "{source} may not call the function {name}."
        )));
    };
    function.caller(documents)?;
    let place = Place {
        api: id,
        stage,
        number,
    };
    let event = event(request, &place)?;
    let failed = format!("The function {name} of a page failed: ");
    let then = move |outcome: Outcome| {
        if outcome.failed {
            return Err(broken(failed + &outcome.payload));
        }
        page(&outcome.payload)
    };
    Ok(Next::Calls(Box::new(Invocation {
        function,
        event,
        then: Box::new(then),
    })))
}

struct Place<'a> {
    api: &'a str,
    stage: &'a str,
    number: &'a str,
}

/// Every value of a name, and the last one alone.
fn collected(pairs: impl Iterator<Item = (String, String)>) -> (Value, Value) {
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, value) in pairs {
        all.entry(name).or_default().push(value);
    }
    if all.is_empty() {
        return (Value::Null, Value::Null);
    }
    let last = |(name, values): (&String, &Vec<String>)| (name.clone(), json!(values.last()));
    (all.iter().map(last).collect(), json!(all))
}

/// The request as a function gets it, without what only concerns the host.
fn event(request: &Request, place: &Place<'_>) -> Answer<Vec<u8>> {
    let Ok(body) = str::from_utf8(&request.body) else {
        refuse!(400, "BadRequestException", "The body is not UTF-8.");
    };
    let own = |(name, value): &(String, String)| {
        let name = name.to_ascii_lowercase();
        let excluded = matches!(
            name.as_str(),
            "connection" | "cookie" | "proxy-authorization" | "x-amz-security-token"
        ) || name.starts_with("x-simulator-")
            || name == "authorization" && value.starts_with("AWS4-HMAC-SHA256 ");
        (!excluded).then(|| (name, value.clone()))
    };
    let (headers, all_headers) = collected(request.headers.iter().filter_map(own));
    let (query, all_query) = collected(request.url.query_pairs().into_owned());
    let event = json!({
        "resource": "/",
        "path": "/",
        "httpMethod": request.method,
        "headers": headers,
        "multiValueHeaders": all_headers,
        "queryStringParameters": query,
        "multiValueQueryStringParameters": all_query,
        "pathParameters": null,
        "stageVariables": null,
        "requestContext": {
            "accountId": ACCOUNT,
            "apiId": place.api,
            "stage": place.stage,
            "requestId": place.number,
            "resourcePath": "/",
            "httpMethod": request.method,
            "path": format!("/{}/", place.stage),
        },
        "body": body,
        "isBase64Encoded": false,
    });
    let event = event.to_string().into_bytes();
    if event.len() > MESSAGE_BYTES {
        refuse!(413, "RequestEntityTooLargeException", "Request Too Long");
    }
    Ok(event)
}

/// What the function returned, as an answer to the browser that asked.
fn page(payload: &str) -> Answer<Response> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Returned {
        status_code: u16,
        #[serde(default)]
        #[expect(dead_code, reason = "the host gives every page the same headers")]
        headers: Option<BTreeMap<String, Value>>,
        #[serde(default)]
        #[expect(dead_code, reason = "the host gives every page the same headers")]
        multi_value_headers: Option<BTreeMap<String, Vec<Value>>>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        is_base64_encoded: bool,
    }
    let malformed = |why: &str| broken(format!("Malformed Lambda proxy response: {why}"));
    let returned: Returned =
        serde_json::from_str(payload).map_err(|error| malformed(&error.to_string()))?;
    if !(200..600).contains(&returned.status_code) || returned.is_base64_encoded {
        return Err(malformed("the status or the encoding is not supported"));
    }
    let body = returned.body.unwrap_or_default();
    let response = Response::new(returned.status_code, body);
    Ok(guarded(
        response.header("content-type", "application/octet-stream"),
    ))
}
