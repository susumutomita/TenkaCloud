//! Lambda: Python functions, each with the rights of its own execution role.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tenkacloud_core::js::{decode_uri_component, hex, iso, same_digest};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, host_header};
use tenkacloud_https::sigv4::mac;
use tenkacloud_python::{MESSAGE_BYTES, Outcome, Program, entries, pack};

use crate::access::{ACCOUNT, Call, Caller, uuid};
use crate::policy::covers;
use crate::refusal::{Answer, Refusal, refuse};
use crate::resources::{Declared, Kind, Planned, Resource};
use crate::store::Documents;
use crate::{Invocation, Next, json_response, sts};

pub(crate) const PATH: &str = "/2015-03-31/functions";
/// Where the code of a function can be fetched for a while.
pub(crate) const CODE: &str = "functions/";
const CODE_MS: i64 = 10 * 60 * 1000;
const SERVICE: &str = "lambda.amazonaws.com";
const RUNTIME: &str = "python3.12";
const MEMORY: &str = "128";

const MAX_FUNCTIONS: usize = 1000;
const MAX_CODE: usize = 256 * 1024;
const MAX_FILES: usize = 64;
const MAX_FILES_BYTES: usize = 1024 * 1024;
const MAX_ENVIRONMENT: usize = 4096;
const MAX_PERMISSIONS: usize = 20;
const FUNCTIONS_IN_A_PAGE: usize = 50;

/// Lets a service call the function.
#[derive(Serialize, Deserialize)]
struct Permission {
    id: String,
    principal: String,
    /// The ARN of what calls it, where `*` stands for any text.
    source: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Function {
    pub name: String,
    pub region: String,
    pub role: String,
    handler: String,
    description: String,
    timeout: u32,
    /// A ZIP archive in Base64.
    code: String,
    environment: BTreeMap<String, String>,
    tags: BTreeMap<String, String>,
    modified: i64,
    revision: String,
    permissions: Vec<Permission>,
}

fn arn(region: &str, name: &str) -> String {
    format!("arn:aws:lambda:{region}:{ACCOUNT}:function:{name}")
}

pub(crate) fn key(region: &str, name: &str) -> String {
    format!("function/{region}/{name}")
}

fn made_of(text: &str, longest: usize, others: &str) -> bool {
    let known = |character: char| character.is_ascii_alphanumeric() || others.contains(character);
    (1..=longest).contains(&text.len()) && text.chars().all(known)
}

macro_rules! invalid {
    ($($message:tt)+) => { refuse!(400, "InvalidParameterValueException", $($message)+) };
}

/// The name in a name or an ARN of a function of this account.
fn named<'a>(region: &str, function: &'a str) -> Answer<&'a str> {
    let name = function.strip_prefix(&*arn(region, ""));
    let name = name.unwrap_or(function);
    if !made_of(name, 64, "_-") {
        invalid!("{function} is not the name of a function in {region}.");
    }
    Ok(name)
}

pub(crate) fn find(documents: &Documents<'_>, region: &str, name: &str) -> Answer<Function> {
    match documents.get(&key(region, name))? {
        Some(function) => Ok(function),
        None => refuse!(
            404,
            "ResourceNotFoundException",
            "Function not found: {}",
            arn(region, name)
        ),
    }
}

fn checked_code(code: &[u8]) -> Answer<()> {
    let files = Some(code).filter(|code| code.len() <= MAX_CODE);
    let files = files.and_then(|code| entries(code).ok());
    let Some(files) = files.filter(|files| (1..=MAX_FILES).contains(&files.len())) else {
        invalid!(
            "The code is not a ZIP archive with 1 to {MAX_FILES} files and at most {} KiB.",
            MAX_CODE / 1024
        );
    };
    let mut bytes = 0;
    for file in files {
        let Ok(content) = file.read() else {
            invalid!("The file {} of the code is damaged.", file.name);
        };
        bytes += content.len();
        if bytes > MAX_FILES_BYTES {
            invalid!(
                "The files of the code are larger than {} KiB.",
                MAX_FILES_BYTES / 1024
            );
        }
    }
    Ok(())
}

impl Function {
    pub fn arn(&self) -> String {
        arn(&self.region, &self.name)
    }

    /// Everything but the role, which may not exist yet.
    fn check(&self) -> Answer<()> {
        let parts = self.handler.rsplit_once('.');
        if !parts
            .is_some_and(|(module, name)| made_of(module, 100, "_-./") && made_of(name, 100, "_"))
        {
            invalid!("The handler names a file and a function, such as index.handler.");
        }
        if !(1..=30).contains(&self.timeout) {
            invalid!("This Simulator runs a function for 1 to 30 seconds.");
        }
        if self.description.len() > 256 {
            invalid!("The description is longer than 256 bytes.");
        }
        let bytes = |(name, value): (&String, &String)| name.len() + value.len();
        let named = |name: &String| {
            made_of(name, 256, "_")
                && name.starts_with(|first: char| first.is_ascii_alphabetic())
                && !name.starts_with("AWS_")
                && !name.starts_with("LAMBDA_")
                && !name.starts_with("PYTHON")
        };
        if self.environment.iter().map(bytes).sum::<usize>() > MAX_ENVIRONMENT
            || !self.environment.keys().all(named)
            || self.environment.values().any(|value| value.contains('\0'))
        {
            invalid!(
                "The environment has at most {MAX_ENVIRONMENT} bytes, and no name that Lambda or Python reserves."
            );
        }
        let short = |(name, value): (&String, &String)| {
            (1..=128).contains(&name.len()) && value.len() <= 256
        };
        if self.tags.len() > 50 || !self.tags.iter().all(short) {
            invalid!("A function has at most 50 tags of 128 and 256 bytes.");
        }
        Ok(())
    }

    fn change_code(&mut self, platform: &dyn Platform, now: i64, code: &[u8]) -> Answer<()> {
        checked_code(code)?;
        self.code = STANDARD.encode(code);
        self.modified = now;
        self.revision = uuid(platform);
        Ok(())
    }

    fn add(&self, call: &Call<'_>, documents: &mut Documents<'_>) -> Answer<()> {
        call.caller.check("lambda:CreateFunction", &self.arn())?;
        call.caller.check("iam:PassRole", &self.role)?;
        if !self.tags.is_empty() {
            call.caller.check("lambda:TagResource", &self.arn())?;
        }
        self.check()?;
        let key = key(&self.region, &self.name);
        if documents.get::<Self>(&key)?.is_some() {
            refuse!(
                409,
                "ResourceConflictException",
                "Function already exist: {}",
                self.name
            );
        }
        if documents.count("function/") >= MAX_FUNCTIONS {
            refuse!(
                429,
                "TooManyRequestsException",
                "There are too many functions."
            );
        }
        if sts::service(documents, &self.role, SERVICE, &self.name)?.is_none() {
            invalid!("The role defined for the function cannot be assumed by Lambda.");
        }
        documents.put(key, self)
    }

    fn configuration(&self) -> Answer<Value> {
        let code = self.code()?;
        let modified = iso(self.modified).replace('Z', "+0000");
        let digest = tenkacloud_core::js::sha256_hex(&code);
        let digest: Vec<u8> = (0..digest.len())
            .step_by(2)
            .filter_map(|at| u8::from_str_radix(&digest[at..at + 2], 16).ok())
            .collect();
        Ok(json!({
            "FunctionName": self.name,
            "FunctionArn": self.arn(),
            "Runtime": RUNTIME,
            "Role": self.role,
            "Handler": self.handler,
            "CodeSize": code.len(),
            "CodeSha256": STANDARD.encode(digest),
            "Description": self.description,
            "Timeout": self.timeout,
            "MemorySize": 128,
            "LastModified": modified,
            "Version": "$LATEST",
            "RevisionId": self.revision,
            "State": "Active",
            "LastUpdateStatus": "Successful",
            "PackageType": "Zip",
            "Environment": { "Variables": self.environment },
        }))
    }

    fn code(&self) -> Answer<Vec<u8>> {
        let code = STANDARD.decode(&self.code);
        code.map_err(|error| tenkacloud_core::error::Fault::internal(error.to_string()).into())
    }

    /// The call of this function with `event`, whose number is `request`.
    pub fn program(&self, event: Vec<u8>, request: &str) -> Answer<Program> {
        let own = [
            ("AWS_REGION", &*self.region),
            ("AWS_DEFAULT_REGION", &self.region),
            ("AWS_LAMBDA_FUNCTION_NAME", &self.name),
            ("AWS_LAMBDA_FUNCTION_VERSION", "$LATEST"),
            ("AWS_LAMBDA_FUNCTION_MEMORY_SIZE", MEMORY),
            ("LAMBDA_TASK_ROOT", "/var/task"),
        ];
        let own = own.map(|(name, value)| (name.to_owned(), value.to_owned()));
        let given = self.environment.clone();
        let context = [
            ("function_name", self.name.clone()),
            ("function_version", "$LATEST".to_owned()),
            ("invoked_function_arn", self.arn()),
            ("memory_limit_in_mb", MEMORY.to_owned()),
            ("aws_request_id", request.to_owned()),
        ];
        let context = context.map(|(name, value)| (name.to_owned(), value.into()));
        Ok(Program {
            code: self.code()?,
            handler: self.handler.clone(),
            event,
            environment: own.into_iter().chain(given).collect(),
            context: Map::from_iter(context),
            timeout_seconds: self.timeout,
        })
    }

    /// Whether `principal` may call the function on behalf of `source`.
    pub fn lets(&self, principal: &str, source: &str) -> bool {
        let mut permissions = self.permissions.iter();
        permissions.any(|one| one.principal == principal && covers(&one.source, source))
    }

    /// The function itself, as the services see it. Fails when Lambda may not assume its role.
    pub fn caller(&self, documents: &Documents<'_>) -> Answer<Caller> {
        match sts::service(documents, &self.role, SERVICE, &self.name)? {
            Some(caller) => Ok(caller),
            None => refuse!(
                403,
                "AccessDenied",
                "The role defined for the function cannot be assumed by Lambda."
            ),
        }
    }
}

pub(crate) fn refused(refusal: &Refusal) -> Response {
    let code = match refusal.code {
        "InternalFailure" => "ServiceException",
        code => crate::json_code(code),
    };
    let body = json!({ "Type": "User", "code": code, "message": refusal.message });
    json_response(refusal.status, "application/json", &body).header("x-amzn-errortype", code)
}

/// What a request to create a function may say.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Creation {
    function_name: String,
    runtime: String,
    role: String,
    handler: String,
    #[serde(default)]
    description: String,
    #[serde(default = "three")]
    timeout: u32,
    #[serde(default = "memory")]
    memory_size: u32,
    #[serde(default = "zip")]
    package_type: String,
    code: Code,
    #[serde(default)]
    environment: Environment,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Code {
    zip_file: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Environment {
    #[serde(default)]
    variables: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Update {
    zip_file: String,
    #[serde(default)]
    revision_id: Option<String>,
}

fn three() -> u32 {
    3
}
fn memory() -> u32 {
    128
}
fn zip() -> String {
    "Zip".to_owned()
}

fn input<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Answer<T> {
    match serde_json::from_slice(body) {
        Ok(input) => Ok(input),
        Err(error) => invalid!("This Simulator does not take this request: {error}"),
    }
}

fn unzipped(code: &str) -> Answer<Vec<u8>> {
    match STANDARD.decode(code) {
        Ok(code) => Ok(code),
        Err(_) => invalid!("ZipFile is not Base64."),
    }
}

fn done(status: u16, body: &Value) -> Next {
    Next::Done(json_response(status, "application/json", body))
}

/// `path` is what comes after [`PATH`].
pub(crate) fn answer(
    call: &Call<'_>,
    request: &Request,
    path: &str,
    documents: &mut Documents<'_>,
    operator_token: &str,
) -> Answer<Next> {
    let query: BTreeMap<String, String> = request.url.query_pairs().into_owned().collect();
    let known = |names: &[&str]| {
        if let Some(name) = query.keys().find(|name| !names.contains(&name.as_str())) {
            invalid!("{name} is not supported here.");
        }
        match query.get("Qualifier") {
            None => Ok(()),
            Some(latest) if latest == "$LATEST" => Ok(()),
            Some(_) => invalid!("This Simulator has no versions and aliases."),
        }
    };
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let (function, what) = match parts[..] {
        [] => ("", ""),
        [function] => (function, ""),
        [function, what] => (function, what),
        _ => ("", "unknown"),
    };
    let Some(function) = decode_uri_component(function) else {
        invalid!("The name of the function is not UTF-8.");
    };
    if function.is_empty() {
        return match (request.method, what) {
            ("GET", "") => {
                known(&["MaxItems", "Marker"])?;
                list(call, &query, documents)
            }
            ("POST", "") => {
                known(&[])?;
                create(call, &request.body, documents)
            }
            _ => unsupported(),
        };
    }
    let name = named(call.region, &function)?;
    let may = |action: &str| {
        let action = format!("lambda:{action}");
        call.caller.check(&action, &arn(call.region, name))
    };
    match (request.method, what) {
        ("GET", "") => {
            known(&["Qualifier"])?;
            may("GetFunction")?;
            let function = find(documents, call.region, name)?;
            let location = location(call, &function, request, operator_token)?;
            Ok(done(
                200,
                &json!({
                    "Configuration": function.configuration()?,
                    "Code": { "RepositoryType": "S3", "Location": location },
                    "Tags": function.tags,
                }),
            ))
        }
        ("GET", "configuration") => {
            known(&["Qualifier"])?;
            may("GetFunctionConfiguration")?;
            let function = find(documents, call.region, name)?;
            Ok(done(200, &function.configuration()?))
        }
        ("DELETE", "") => {
            known(&[])?;
            may("DeleteFunction")?;
            find(documents, call.region, name)?;
            documents.remove(&key(call.region, name));
            Ok(Next::Done(Response::new(204, "")))
        }
        ("PUT", "code") => {
            known(&[])?;
            may("UpdateFunctionCode")?;
            let update: Update = input(&request.body)?;
            let mut function = find(documents, call.region, name)?;
            if update.revision_id.is_some_and(|id| id != function.revision) {
                refuse!(
                    412,
                    "PreconditionFailedException",
                    "The RevisionId provided does not match the latest RevisionId."
                );
            }
            function.change_code(call.platform, call.now, &unzipped(&update.zip_file)?)?;
            documents.put(key(call.region, name), &function)?;
            Ok(done(200, &function.configuration()?))
        }
        ("POST", "invocations") => {
            known(&["Qualifier"])?;
            may("InvokeFunction")?;
            let function = find(documents, call.region, name)?;
            function.caller(documents)?;
            invoke(function, request)
        }
        _ => unsupported(),
    }
}

fn unsupported() -> Answer<Next> {
    refuse!(
        501,
        "NotImplementedException",
        "This Simulator does not have this operation of Lambda."
    )
}

fn list(
    call: &Call<'_>,
    query: &BTreeMap<String, String>,
    documents: &Documents<'_>,
) -> Answer<Next> {
    call.caller.check("lambda:ListFunctions", "*")?;
    let most = query
        .get("MaxItems")
        .map_or(Ok(FUNCTIONS_IN_A_PAGE), |most| most.parse());
    let Some(most) = most.ok().filter(|most| (1..=10_000).contains(most)) else {
        invalid!("MaxItems is from 1 to 10000.");
    };
    let mut functions: Vec<Function> = documents.list(&key(call.region, ""))?;
    functions.retain(|function| call.caller.reaches(&function.arn()));
    if let Some(marker) = query.get("Marker") {
        functions.retain(|function| function.name > *marker);
    }
    let more = functions.len() > most.min(FUNCTIONS_IN_A_PAGE);
    functions.truncate(most.min(FUNCTIONS_IN_A_PAGE));
    let next = functions.last().filter(|_| more).map(|last| &last.name);
    let shown = functions.iter().map(Function::configuration);
    let shown = shown.collect::<Answer<Vec<_>>>()?;
    Ok(done(
        200,
        &json!({ "Functions": shown, "NextMarker": next }),
    ))
}

fn create(call: &Call<'_>, body: &[u8], documents: &mut Documents<'_>) -> Answer<Next> {
    let new: Creation = input(body)?;
    let mut function = Function {
        name: named(call.region, &new.function_name)?.to_owned(),
        region: call.region.to_owned(),
        role: new.role,
        handler: new.handler,
        description: new.description,
        timeout: new.timeout,
        code: String::new(),
        environment: new.environment.variables,
        tags: new.tags,
        modified: 0,
        revision: String::new(),
        permissions: Vec::new(),
    };
    of_this_kind(
        &new.runtime,
        &new.memory_size.to_string(),
        &new.package_type,
    )?;
    function.change_code(call.platform, call.now, &unzipped(&new.code.zip_file)?)?;
    function.add(call, documents)?;
    Ok(done(201, &function.configuration()?))
}

fn of_this_kind(runtime: &str, memory: &str, package: &str) -> Answer<()> {
    if (runtime, memory, package) != (RUNTIME, MEMORY, "Zip") {
        invalid!("This Simulator runs {RUNTIME} functions in ZIP archives, with {MEMORY} MB.");
    }
    Ok(())
}

fn invoke(function: Function, request: &Request) -> Answer<Next> {
    let header = |name: &str| request.header_value(name).unwrap_or_default();
    let tail = match header("x-amz-log-type") {
        "" | "None" => false,
        "Tail" => true,
        _ => invalid!("The log type is None or Tail."),
    };
    if !header("x-amz-client-context").is_empty() {
        invalid!("This Simulator takes no client context.");
    }
    match header("x-amz-invocation-type") {
        "" | "RequestResponse" => {}
        "DryRun" => return Ok(Next::Done(Response::new(204, ""))),
        kind => refuse!(
            501,
            "NotImplementedException",
            "This Simulator has no invocations of the type {kind}."
        ),
    }
    let event = match &request.body[..] {
        [] => b"{}".to_vec(),
        event if event.len() > MESSAGE_BYTES => invalid!("The event is too long."),
        event => event.to_vec(),
    };
    if serde_json::from_slice::<serde::de::IgnoredAny>(&event).is_err() {
        refuse!(
            400,
            "InvalidRequestContentException",
            "Could not parse request body into json."
        );
    }
    let then = move |outcome: Outcome| {
        let mut response = Response::new(200, outcome.payload)
            .header("content-type", "application/json")
            .header("x-amz-executed-version", "$LATEST");
        if outcome.failed {
            response = response.header("x-amz-function-error", "Unhandled");
        }
        if tail {
            response = response.header("x-amz-log-result", &STANDARD.encode(outcome.log));
        }
        Ok(response)
    };
    Ok(Next::Calls(Box::new(Invocation {
        function,
        event,
        then: Box::new(then),
    })))
}

fn seal(operator_token: &str, function: &Function, expires: i64) -> Answer<String> {
    let what = format!("code\n{}\n{}\n{expires}", function.arn(), function.revision);
    Ok(hex(&mac(operator_token.as_bytes(), &what)?))
}

/// An address for this code alone, which needs no signature for a while.
fn location(
    call: &Call<'_>,
    function: &Function,
    request: &Request,
    operator_token: &str,
) -> Answer<String> {
    let expires = call.now + CODE_MS;
    Ok(format!(
        "http://{}/_simulator/{CODE}{}/{}?expires={expires}&seal={}",
        host_header(&request.url),
        function.region,
        function.name,
        seal(operator_token, function, expires)?
    ))
}

/// Answers a [`location`], of which `path` is what comes after [`CODE`].
pub(crate) fn code(
    request: &Request,
    path: &str,
    now: i64,
    documents: &Documents<'_>,
    operator_token: &str,
) -> Answer<Response> {
    let query: BTreeMap<String, String> = request.url.query_pairs().into_owned().collect();
    let expires = query
        .get("expires")
        .and_then(|expires| expires.parse().ok());
    let expires = expires.filter(|expires| now < *expires);
    if let (Some((region, name)), Some(expires), Some(given)) =
        (path.split_once('/'), expires, query.get("seal"))
        && let Some(function) = documents.get::<Function>(&key(region, name))?
        && same_digest(&seal(operator_token, &function, expires)?, given)
    {
        return Ok(Response::new(200, function.code()?)
            .header("content-type", "application/zip")
            .header(
                "content-disposition",
                "attachment; filename=\"function.zip\"",
            )
            .header("cache-control", "no-store")
            .header("x-content-type-options", "nosniff"));
    }
    refuse!(403, "AccessDenied", "The address has expired.")
}

pub(crate) struct Functions;

/// The function that a template declares.
fn declared(
    properties: &Map<String, Value>,
    region: &str,
    name: &str,
) -> Answer<(Function, Vec<u8>)> {
    let text = |name: &str| properties.get(name).and_then(Value::as_str);
    let code = properties.get("Code").and_then(Value::as_object);
    let source = code.filter(|code| code.len() == 1);
    let Some(source) = source.and_then(|code| code.get("ZipFile")?.as_str()) else {
        invalid!("This Simulator takes only the Code ZipFile in a template.");
    };
    of_this_kind(
        text("Runtime").unwrap_or_default(),
        text("MemorySize").unwrap_or(MEMORY),
        text("PackageType").unwrap_or("Zip"),
    )?;
    let mut environment = BTreeMap::new();
    if let Some(given) = properties.get("Environment") {
        let variables = given.as_object().filter(|given| given.len() == 1);
        let variables = variables.and_then(|given| given.get("Variables")?.as_object());
        let Some(variables) = variables else {
            invalid!("The Environment has Variables, and nothing else.");
        };
        for (name, value) in variables {
            let Some(value) = value.as_str() else {
                invalid!("The variable {name} is not a text.");
            };
            environment.insert(name.clone(), value.to_owned());
        }
    }
    let mut tags = BTreeMap::new();
    let list = properties.get("Tags").and_then(Value::as_array);
    for tag in list.into_iter().flatten() {
        let part = |name: &str| tag.get(name)?.as_str().map(str::to_owned);
        let (Some(name), Some(value)) = (part("Key"), part("Value")) else {
            invalid!("A tag has a Key and a Value.");
        };
        tags.insert(name, value);
    }
    let Ok(timeout) = text("Timeout").unwrap_or("3").parse() else {
        invalid!("The Timeout is not a number of seconds.");
    };
    let function = Function {
        name: name.to_owned(),
        region: region.to_owned(),
        role: text("Role").unwrap_or_default().to_owned(),
        handler: text("Handler").unwrap_or_default().to_owned(),
        description: text("Description").unwrap_or_default().to_owned(),
        timeout,
        code: String::new(),
        environment,
        tags,
        modified: 0,
        revision: String::new(),
        permissions: Vec::new(),
    };
    function.check()?;
    Ok((function, pack(&[("index.py", source.as_bytes())])?))
}

impl Kind for Functions {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&[
            "FunctionName",
            "Description",
            "Runtime",
            "Handler",
            "Timeout",
            "MemorySize",
            "Role",
            "Environment",
            "Tags",
            "Code",
            "PackageType",
        ])?;
        for name in [
            "Description",
            "Runtime",
            "Handler",
            "Timeout",
            "MemorySize",
            "Role",
        ] {
            declared.text(name)?;
        }
        declared.list("Tags")?;
        let name = declared.text("FunctionName")?;
        let name = name.map_or_else(|| declared.name(64), str::to_owned);
        named(declared.region, &name)?;
        let (function, code) = self::declared(declared.properties, declared.region, &name)?;
        checked_code(&code)?;
        Ok(Planned::new(&name).attribute("Arn", function.arn()))
    }

    // The creation itself checks what it takes.
    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let arn = arn(region, &resource.physical);
        let actions = deleting.then(|| ("lambda:DeleteFunction".to_owned(), arn));
        actions.into_iter().collect()
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let (mut function, code) =
            self::declared(&resource.properties, call.region, &resource.physical)?;
        function.change_code(call.platform, call.now, &code)?;
        function.add(call, documents)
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

pub(crate) struct Permissions;

fn function_of<'a>(region: &str, resource: &'a Resource) -> Answer<&'a str> {
    let function = resource.properties.get("FunctionName");
    named(region, function.and_then(Value::as_str).unwrap_or_default())
}

impl Kind for Permissions {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&["FunctionName", "Action", "Principal", "SourceArn"])?;
        let text = |name: &str| declared.text(name).map(Option::unwrap_or_default);
        named(declared.region, text("FunctionName")?)?;
        if text("Action")? != "lambda:InvokeFunction" {
            invalid!("This Simulator has only permissions for lambda:InvokeFunction.");
        }
        let source = format!("arn:aws:execute-api:{}:{ACCOUNT}:", declared.region);
        let own = text("SourceArn")?.strip_prefix(&source);
        // The API itself has to be named: any other one could belong to another team.
        let api = own.and_then(|own| own.split_once('/')).map(|(api, _)| api);
        if text("Principal")? != crate::gateway::SERVICE
            || !api.is_some_and(|api| made_of(api, 64, ""))
        {
            invalid!(
                "This Simulator lets only one API of API Gateway call a function, by its SourceArn."
            );
        }
        Ok(Planned::new(&declared.name(100)))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let action = if deleting {
            "lambda:RemovePermission"
        } else {
            "lambda:AddPermission"
        };
        let function = function_of(region, resource).unwrap_or_default();
        vec![(action.to_owned(), arn(region, function))]
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        _: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let text = |name: &str| {
            let text = resource.properties.get(name).and_then(Value::as_str);
            text.unwrap_or_default().to_owned()
        };
        let name = function_of(call.region, resource)?;
        let mut function = find(documents, call.region, name)?;
        if function.permissions.len() >= MAX_PERMISSIONS {
            refuse!(
                400,
                "PolicyLengthExceededException",
                "The function has too many permissions."
            );
        }
        function.permissions.push(Permission {
            id: resource.physical.clone(),
            principal: text("Principal"),
            source: text("SourceArn"),
        });
        documents.put(key(call.region, name), &function)
    }

    fn delete(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        let key = key(call.region, function_of(call.region, resource)?);
        let Some(mut function) = documents.get::<Function>(&key)? else {
            return Ok(());
        };
        function
            .permissions
            .retain(|one| one.id != resource.physical);
        documents.put(key, &function)
    }
}
