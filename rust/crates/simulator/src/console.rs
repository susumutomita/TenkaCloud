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
use crate::xml::Form;

mod pages;

use self::pages::{HOME, PARAMETER, Reader, japanese};

const HANDOFF_MS: i64 = 60 * 1000;
const VISIT_MS: i64 = 15 * 60 * 1000;
const MAX_OPEN: usize = 10_000;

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
            ("GET", "login") => Ok(page(&pages::login(japanese(visit.request)))),
            ("POST", "login") => self.redeem(visit, form()?.text("handoff"), documents),
            ("GET" | "POST", path) if path.starts_with("console") => {
                self.show(visit, form, documents)
            }
            _ => refuse!(404, "NotFound", "There is nothing here."),
        }
    }

    fn show(
        &self,
        visit: &Visit<'_>,
        form: impl FnOnce() -> Answer<Form>,
        documents: &mut Documents<'_>,
    ) -> Answer<Response> {
        let pass = self.pass(visit)?.clone();
        let caller = visit.sessions.caller(&pass.session, documents, visit.now)?;
        let call = Call {
            caller: &caller,
            region: &pass.region,
            now: visit.now,
            platform: visit.platform,
            machines: None,
        };
        let reader = Reader {
            japanese: japanese(visit.request),
            region: &pass.region,
            arn: &caller.arn,
        };
        let find = |documents: &Documents<'_>| {
            ssm::find(&call, documents, "ssm:GetParameter", &pass.parameter)
        };
        let existing = |documents: &Documents<'_>| {
            let Some(found) = find(documents)? else {
                let name = &pass.parameter;
                refuse!(404, "ParameterNotFound", "There is no parameter {name}.");
            };
            Ok(found)
        };
        Ok(match (visit.request.method, visit.path) {
            ("GET", "console") => {
                let mut asked = visit.request.url.query_pairs();
                let search = asked.find(|(name, _)| name == "service");
                page(&reader.home(&search.map(|(_, value)| value).unwrap_or_default()))
            }
            ("GET", "console/parameters") => page(&reader.list(find(documents)?.as_ref())),
            ("GET", "console/parameter") => page(&reader.detail(&existing(documents)?)),
            ("GET", "console/parameter/edit") => page(&reader.edit(&existing(documents)?)),
            ("POST", "console/parameter/edit") => {
                let parameter = Parameter {
                    name: pass.parameter.clone(),
                    kind: String::new(),
                    value: form()?.text("value").to_owned(),
                    description: String::new(),
                    version: 0,
                    modified: visit.now,
                };
                ssm::put(&call, documents, parameter, true)?;
                redirect(PARAMETER)
            }
            _ => refuse!(404, "NotFound", "There is nothing here."),
        })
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
        "This page has expired. Open it again from the participant portal. / この画面の期限が切れました。参加者画面から開き直してください。",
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

fn page(html: &str) -> Response {
    guarded(Response::new(200, html).header("content-type", "text/html; charset=utf-8"))
}

pub(crate) fn refused(refusal: &Refusal) -> Response {
    let html = pages::refused(refusal.code, &refusal.message);
    let response = Response::new(refusal.status, html);
    guarded(response.header("content-type", "text/html; charset=utf-8"))
}
