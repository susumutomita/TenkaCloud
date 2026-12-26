//! The screens of the simulated account: one parameter, for whoever has a role that may read it.
//!
//! The portal signs a request with the participant's own role session and gets a code. The browser
//! exchanges the code for a cookie that stands for that session, and for that parameter alone.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use tenkacloud_core::js::{hex, iso, sha256_hex};
use tenkacloud_core::platform::Platform;
use tenkacloud_https::message::{Request, Response, host_header};

use crate::access::{Call, Caller, REGIONS, authenticate};
use crate::refusal::{Answer, Refusal, refuse};
use crate::ssm::{self, Parameter, valid_name};
use crate::store::Documents;
use crate::sts::Sessions;
use crate::xml::{Form, element, escape};

const HANDOFF_MS: i64 = 60 * 1000;
const VISIT_MS: i64 = 15 * 60 * 1000;
const MAX_OPEN: usize = 10_000;
const HOME: &str = "/_simulator/console";
const PARAMETER: &str = "/_simulator/console/parameter";

/// A role session's way to one parameter.
#[derive(Clone)]
struct Pass {
    session: String,
    region: String,
    parameter: String,
    expires: i64,
}

pub(crate) struct Console {
    /// Its own, as browsers send the cookies of one address to all of its ports.
    cookie: String,
    /// By the digest of the code.
    handoffs: BTreeMap<String, Pass>,
    /// By the digest of the cookie.
    visits: BTreeMap<String, Pass>,
}

pub(crate) struct Visit<'a> {
    /// Below `/_simulator/`.
    pub path: &'a str,
    pub request: &'a Request,
    pub now: i64,
    pub platform: &'a dyn Platform,
    pub operator_token: &'a str,
    pub sessions: &'a Sessions,
}

fn secret(platform: &dyn Platform) -> String {
    let mut bytes = [0; 32];
    platform.random(&mut bytes);
    hex(&bytes)
}

fn keep(passes: &mut BTreeMap<String, Pass>, secret: &str, pass: Pass, now: i64) -> Answer<()> {
    passes.retain(|_, pass| now < pass.expires);
    if passes.len() >= MAX_OPEN {
        refuse!(429, "Throttling", "Too many consoles are open.");
    }
    passes.insert(sha256_hex(secret), pass);
    Ok(())
}

impl Console {
    pub fn new(platform: &dyn Platform) -> Self {
        let mut own = [0; 4];
        platform.random(&mut own);
        Self {
            cookie: format!("tenkacloud_simulator_{}", hex(&own)),
            handoffs: BTreeMap::new(),
            visits: BTreeMap::new(),
        }
    }

    pub fn answer(&mut self, visit: &Visit<'_>, documents: &mut Documents<'_>) -> Answer<Response> {
        let form = || {
            same_origin(visit.request)?;
            Form::parse(&visit.request.body)
        };
        match (visit.request.method, visit.path) {
            ("POST", "v1/console-handoffs") => self.issue(visit, documents),
            ("GET", "console.css") => Ok(file("text/css", include_str!("console.css"))),
            ("GET", "login.js") => Ok(file("text/javascript", include_str!("login.js"))),
            ("GET", "login") => Ok(page(visit, None, &login(visit))),
            ("POST", "login") => self.redeem(visit, form()?.text("handoff"), documents),
            (method @ ("GET" | "POST"), "console" | "console/parameter") => {
                let pass = self.pass(visit)?.clone();
                let caller = visit.sessions.caller(&pass.session, documents, visit.now)?;
                let call = Call {
                    caller: &caller,
                    region: &pass.region,
                    now: visit.now,
                    platform: visit.platform,
                    machines: None,
                };
                match (method, visit.path) {
                    (_, "console") => Ok(page(visit, Some(&call), &home(visit, &pass))),
                    ("GET", _) => {
                        let body = detail(visit, &call, &pass, documents)?;
                        Ok(page(visit, Some(&call), &body))
                    }
                    _ => {
                        let value = form()?.text("value").to_owned();
                        let parameter = Parameter {
                            name: pass.parameter,
                            kind: String::new(),
                            value,
                            description: String::new(),
                            version: 0,
                            modified: visit.now,
                        };
                        ssm::put(&call, documents, parameter, true)?;
                        Ok(redirect(PARAMETER))
                    }
                }
            }
            _ => refuse!(404, "NotFound", "There is nothing here."),
        }
    }

    fn issue(&mut self, visit: &Visit<'_>, documents: &Documents<'_>) -> Answer<Response> {
        let (sessions, now) = (visit.sessions, visit.now);
        let known = authenticate(
            visit.request,
            visit.operator_token,
            sessions,
            documents,
            now,
        )?;
        let (Caller { session, .. }, _, "sts") = known else {
            refuse!(403, "AccessDenied", "The request is not signed for sts.");
        };
        let Some((session, ends)) = session else {
            refuse!(403, "AccessDenied", "Only a role session opens a console.");
        };
        let wanted: Value = serde_json::from_slice(&visit.request.body).unwrap_or_default();
        let text = |name: &str| wanted.get(name).and_then(Value::as_str);
        let (Some(parameter), Some(region)) = (text("ParameterName"), text("Region")) else {
            refuse!(400, "ValidationError", "Name a parameter and its region.");
        };
        if !valid_name(parameter) || !REGIONS.contains(&region) {
            refuse!(400, "ValidationError", "There is no such parameter.");
        }
        let code = secret(visit.platform);
        let pass = Pass {
            session,
            region: region.to_owned(),
            parameter: parameter.to_owned(),
            expires: ends.min(now + HANDOFF_MS),
        };
        let body = json!({ "Code": code, "ExpiresAt": iso(pass.expires) });
        keep(&mut self.handoffs, &code, pass, now)?;
        Ok(crate::json_response(200, "application/json", &body))
    }

    fn redeem(
        &mut self,
        visit: &Visit<'_>,
        code: &str,
        documents: &Documents<'_>,
    ) -> Answer<Response> {
        let pass = self.handoffs.remove(&sha256_hex(code));
        let Some(mut pass) = pass.filter(|pass| visit.now < pass.expires) else {
            return Err(signed_out());
        };
        let caller = visit.sessions.caller(&pass.session, documents, visit.now)?;
        let ends = caller.session.map_or(0, |(_, ends)| ends);
        pass.expires = ends.min(visit.now + VISIT_MS);
        let cookie = secret(visit.platform);
        let seconds = (pass.expires - visit.now) / 1000;
        keep(&mut self.visits, &cookie, pass, visit.now)?;
        let cookie = format!(
            "{}={cookie}; Path=/_simulator/; Max-Age={seconds}; HttpOnly; SameSite=Strict",
            self.cookie
        );
        Ok(redirect(HOME).header("set-cookie", &cookie))
    }

    fn pass(&self, visit: &Visit<'_>) -> Answer<&Pass> {
        let cookies = visit.request.header_value("cookie").unwrap_or_default();
        let mut cookies = cookies
            .split("; ")
            .filter_map(|cookie| cookie.split_once('='));
        let own = cookies.find(|(name, _)| *name == self.cookie);
        let pass = own.and_then(|(_, value)| self.visits.get(&sha256_hex(value)));
        pass.filter(|pass| visit.now < pass.expires)
            .ok_or_else(signed_out)
    }
}

fn signed_out() -> Refusal {
    Refusal::new(
        401,
        "SignedOut",
        "この画面の期限が切れました。参加者画面から開き直してください。 / This page has expired. Open it again from the participant portal.",
    )
}

/// A form of this page, not of another site.
fn same_origin(request: &Request) -> Answer<()> {
    let own = format!("http://{}", host_header(&request.url));
    let elsewhere = request
        .header_value("origin")
        .is_some_and(|origin| origin != own)
        || request
            .header_value("sec-fetch-site")
            .is_some_and(|site| site == "cross-site");
    if elsewhere {
        refuse!(403, "AccessDenied", "The form belongs to another site.");
    }
    Ok(())
}

fn guarded(response: Response) -> Response {
    let policy = "default-src 'none'; style-src 'self'; script-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";
    response
        .header("cache-control", "no-store")
        .header("content-security-policy", policy)
        // With `no-referrer`, a browser would hide the origin of the forms of these pages too.
        .header("referrer-policy", "same-origin")
        .header("x-content-type-options", "nosniff")
}

fn file(content_type: &str, body: &str) -> Response {
    guarded(Response::new(200, body).header("content-type", content_type))
}

fn redirect(to: &str) -> Response {
    guarded(Response::new(303, "").header("location", to))
}

/// The text in the language that the browser prefers.
fn told<'a>(visit: &Visit<'_>, japanese: &'a str, english: &'a str) -> &'a str {
    let languages = visit
        .request
        .header_value("accept-language")
        .unwrap_or("ja");
    if languages.starts_with("ja") {
        japanese
    } else {
        english
    }
}

fn html(language: &str, bar: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"{language}\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <title>TenkaCloud Simulator</title><link rel=\"stylesheet\" href=\"/_simulator/console.css\">\
         <header><strong>TenkaCloud Simulator</strong>{bar}</header><main>{body}</main></html>"
    )
}

fn page(visit: &Visit<'_>, call: Option<&Call<'_>>, body: &str) -> Response {
    let bar = |call: &Call<'_>| element("span", call.region) + &element("span", &call.caller.arn);
    let bar = call.map(bar).unwrap_or_default();
    let html = html(told(visit, "ja", "en"), &bar, body);
    guarded(Response::new(200, html).header("content-type", "text/html; charset=utf-8"))
}

pub(crate) fn refused(refusal: &Refusal) -> Response {
    let body = format!(
        "<h1>{}</h1>{}<p><a href=\"{HOME}\">TenkaCloud Simulator</a></p>",
        escape(refusal.code),
        element("p", &refusal.message)
    );
    let response = Response::new(refusal.status, html("ja", "", &body));
    guarded(response.header("content-type", "text/html; charset=utf-8"))
}

/// The code comes after `#`, so that no server or log ever sees it in an address.
fn login(visit: &Visit<'_>) -> String {
    format!(
        "<h1>{}</h1><p>{}</p><script src=\"/_simulator/login.js\"></script>",
        told(visit, "サインイン", "Sign in"),
        told(
            visit,
            "コンソールを開いています。",
            "The console is opening."
        )
    )
}

fn home(visit: &Visit<'_>, pass: &Pass) -> String {
    format!(
        "<nav>Systems Manager</nav><h1>{}</h1><table><tr><th>{}</th></tr>\
         <tr><td><a href=\"{PARAMETER}\">{}</a></td></tr></table>",
        told(visit, "パラメータストア", "Parameter Store"),
        told(visit, "名前", "Name"),
        escape(&pass.parameter)
    )
}

fn detail(
    visit: &Visit<'_>,
    call: &Call<'_>,
    pass: &Pass,
    documents: &Documents<'_>,
) -> Answer<String> {
    let found = ssm::find(call, documents, "ssm:GetParameter", &pass.parameter)?;
    let Some(found) = found else {
        refuse!(
            404,
            "ParameterNotFound",
            "There is no parameter {}.",
            pass.parameter
        );
    };
    let row = |name: &str, text: &str| format!("<tr><th>{name}</th><td>{}</td></tr>", escape(text));
    let rows = [
        row(told(visit, "名前", "Name"), &found.name),
        row(told(visit, "説明", "Description"), &found.description),
        row(told(visit, "タイプ", "Type"), &found.kind),
        row(
            told(visit, "バージョン", "Version"),
            &found.version.to_string(),
        ),
        row(
            told(visit, "最終更新", "Last modified"),
            &iso(found.modified),
        ),
    ];
    Ok(format!(
        "<nav>Systems Manager › <a href=\"{HOME}\">{}</a></nav><h1>{}</h1><table>{}</table>\
         <form method=\"post\"><label for=\"value\">{}</label>\
         <textarea id=\"value\" name=\"value\" rows=\"4\" spellcheck=\"false\">\n{}</textarea>\
         <button>{}</button></form>",
        told(visit, "パラメータストア", "Parameter Store"),
        escape(&found.name),
        rows.concat(),
        told(visit, "値", "Value"),
        escape(&found.value),
        told(visit, "変更を保存", "Save changes"),
    ))
}
