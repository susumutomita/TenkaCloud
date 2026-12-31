//! The host console and participant portal listeners. They have distinct origins: the admin
//! listener has no participant routes, and binds loopback unless a TLS-terminating proxy
//! publishes it at an advertised origin.

use std::cell::RefCell;
use std::net::IpAddr;
use std::rc::Rc;

use hyper::header;
use hyper::{Method, Uri};
use tenkacloud_core::api::{ApiRequest, ApiResponse};
use tenkacloud_core::domain::HostingDomain;
use tenkacloud_core::engine::VpnAuthorizer;
use tenkacloud_core::error::{Result, refuse};
use tenkacloud_core::fail;
use tenkacloud_core::front::{Answer, InvalidCredentials, Role, Route, Site, guessed_credential};
use tokio::net::TcpListener;
use tokio::sync::watch;
use url::Url;

use crate::updates;

use super::terminal::TerminalTransport;
use super::transport::{Reply, Request, Server, error_reply, handler, json_reply, origin, reply};
use super::web::{WebFiles, serve};

pub struct ListenerOptions {
    pub role: Role,
    pub hostname: String,
    /// The public origin the proxy serves; responses and origin checks use it, not the bind.
    pub advertised: Option<String>,
    pub behind_proxy: bool,
    /// Native ingress already rejects spoofed source addresses; headers are never identities.
    pub vpn: Option<Rc<dyn VpnAuthorizer>>,
    pub files: Rc<dyn WebFiles>,
    pub local_organizer: Option<String>,
    pub participant_origin: Option<String>,
    /// Presentation only; never changes role, origin checks, or authorization.
    pub local_play: bool,
}

/// Behind a proxy every socket is the proxy's, so one attacker's failures would lock out everyone.
/// The rightmost `X-Forwarded-For` entry is the one the trusted proxy appended; entries to its
/// left come from the client and can be forged.
pub(crate) fn client_address(request: &Request, behind_proxy: bool) -> String {
    let forwarded = request
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back();
    let appended = forwarded
        .filter(|_| behind_proxy)
        .and_then(|chain| chain.to_str().ok()?.rsplit(',').next())
        .map(str::trim)
        .filter(|address| !address.is_empty());
    appended.map_or_else(|| request.remote.ip().to_string(), str::to_owned)
}

fn loopback(address: IpAddr) -> bool {
    address.to_canonical().is_loopback()
}

struct Listener {
    options: ListenerOptions,
    site: Site,
    domain: Rc<HostingDomain>,
    limiter: InvalidCredentials,
    terminals: TerminalTransport,
    updates: RefCell<Option<watch::Receiver<updates::State>>>,
}

impl Listener {
    fn configuration(&self) -> Reply {
        let connection = &self.domain.settings.account_connection;
        let region = connection.as_ref().map(|connection| connection.region());
        let has_aws = self.domain.engine.has_aws();
        let mut config = self
            .site
            .configuration(has_aws, region, self.options.local_play);
        if let Some(organizer) = &self.options.local_organizer {
            config["localOrganizer"] = organizer.clone().into();
        }
        if self.updates.borrow().is_some() {
            config["updateCheck"] = true.into();
        }
        json_reply(200, &config)
    }

    async fn handle(self: Rc<Self>, mut request: Request) -> Result<Reply> {
        if let Some(upgrade) = request.upgrade.take() {
            return Ok(match self.site.role {
                // The console has no protocol to change to.
                Role::Admin => reply(404, &[(header::CONNECTION, "close")], ""),
                Role::Participant => self.terminals.upgrade(&request, upgrade, &self.site.origin),
            });
        }
        // Platform health checks reach the container directly, with its own Host header.
        let direct = self.options.advertised.is_some() && request.target == "/healthz";
        if direct && request.method == Method::GET {
            return Ok(json_reply(200, &self.site.health()));
        }
        let (url, route) = self.site.route(&request)?;
        match route {
            Route::Health => Ok(json_reply(200, &self.site.health())),
            Route::Configuration => Ok(self.configuration()),
            Route::File(file) => serve(&*self.options.files, &file, &request),
            Route::Api(path) => {
                self.api(&mut request, &path, url.query().unwrap_or_default())
                    .await
            }
        }
    }

    async fn api(&self, request: &mut Request, path: &str, query: &str) -> Result<Reply> {
        let remote = client_address(request, self.options.behind_proxy);
        let guarded = self.site.takes_credentials(request, path);
        if guarded {
            self.limiter.assert_allowed(&remote, self.domain.now())?;
        }
        let trusted = self.evaluation_trusted(request);
        let address = request.remote.ip().to_string();
        let head = request.head.clone();
        let body = async |limit| request.text(limit).await;
        let call = async |mut api: ApiRequest| {
            api.external_evaluation_trusted = trusted;
            if self.site.role == Role::Admin {
                if api.method == "GET" && api.path == "/host/update-notice" {
                    let Some(mut state) = self.updates.borrow().clone() else {
                        return Err(refuse(404, "Update checks are unavailable."));
                    };
                    // Apply exactly the same session and key policy as other organizer calls.
                    self.domain
                        .admin(ApiRequest {
                            path: "/host/me".to_owned(),
                            ..api
                        })
                        .await?;
                    return Ok(ApiResponse::ok(serde_json::json!(
                        updates::notice(&mut state).await
                    )));
                }
                return self.domain.admin(api).await;
            }
            if let Some(vpn) = &self.options.vpn {
                let team = self.domain.authenticate_participant(&api)?.team;
                vpn.authorize(&address, &team.event_id, &team.team_id)?;
            }
            self.domain.participant(api).await
        };
        let answer = self.site.api(&head, path, query, body, call).await;
        if guarded && answer.as_ref().is_err_and(guessed_credential) {
            self.limiter.record(remote, self.domain.now());
        }
        Ok(match answer? {
            Answer::Json(response) => json_reply(response.status, &response.body),
            Answer::Redirect(location) => {
                let headers = [
                    (header::LOCATION, location),
                    (header::CACHE_CONTROL, "no-store"),
                ];
                reply(303, &headers, "")
            }
        })
    }

    /// Only a process on this machine, reached without any proxy, may act as an evaluator.
    fn evaluation_trusted(&self, request: &Request) -> bool {
        const FORWARDED: [&str; 4] = [
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
        ];
        matches!(self.options.hostname.as_str(), "127.0.0.1" | "::1")
            && loopback(request.remote.ip())
            && !self.options.behind_proxy
            && self.options.advertised.is_none()
            && !FORWARDED
                .iter()
                .any(|name| request.headers.contains_key(*name))
    }
}

/// One running listener.
pub struct HttpHost {
    pub origin: String,
    pub bound_port: u16,
    listener: Rc<Listener>,
    server: Server,
}

impl HttpHost {
    pub fn start(
        listening: TcpListener,
        options: ListenerOptions,
        domain: Rc<HostingDomain>,
    ) -> Result<Self> {
        let exposed = options.hostname != "127.0.0.1" && options.advertised.is_none();
        if options.role == Role::Admin && exposed {
            fail!("The host console must bind to IPv4 loopback.");
        }
        let bound_port = match listening.local_addr() {
            Ok(address) => address.port(),
            Err(error) => fail!("The HTTP server has no TCP address: {error}"),
        };
        let origin_text = options
            .advertised
            .clone()
            .unwrap_or_else(|| origin(&options.hostname, bound_port));
        let portal = options.participant_origin.clone();
        let site = Site::new(options.role, &origin_text, portal)?;
        let terminals = TerminalTransport::new(Rc::clone(&domain), options.vpn.clone());
        let listener = Rc::new(Listener {
            options,
            site,
            domain,
            limiter: InvalidCredentials::default(),
            terminals,
            updates: RefCell::default(),
        });
        let serving = Rc::clone(&listener);
        let server = Server::start(
            listening,
            handler(move |request| {
                let listener = Rc::clone(&serving);
                async move {
                    let domain = Rc::clone(&listener.domain);
                    let answer = listener.handle(request).await;
                    Ok(answer.unwrap_or_else(|error| {
                        if error.host_error().is_none() {
                            domain.platform.log(&error.to_string());
                        }
                        error_reply(&error)
                    }))
                }
            }),
        );
        Ok(Self {
            origin: origin_text,
            bound_port,
            listener,
            server,
        })
    }

    pub(crate) fn check_update(&self, release: &'static str) {
        if self.listener.options.role == Role::Admin {
            *self.listener.updates.borrow_mut() = updates::start(release);
        }
    }

    pub async fn close(&self) -> Result<()> {
        let terminals = match self.listener.options.role {
            Role::Admin => Ok(()),
            Role::Participant => self.listener.terminals.close().await,
        };
        self.server.close().await;
        terminals
    }
}

/// The path and query of a request target, for building an upstream request.
pub fn path_and_query(url: &Url) -> Result<Uri> {
    let target = &url[url::Position::BeforePath..url::Position::AfterQuery];
    target
        .parse()
        .map_err(|_| refuse(400, "Malformed request target."))
}
