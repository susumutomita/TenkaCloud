//! Loopback access to services on internal-only networks. Docker publishes no ports there, and
//! those networks stay internal, so this host carries raw TCP to the verified container itself.

use std::cell::{Cell, RefCell};
use std::future::pending;
use std::io;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{LocalBoxFuture, Shared};
use regex::Regex;
use rustix::io::Errno;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::{fail, js};
use tenkacloud_network::{NetworkPlan, RelayBinding, RelayTarget};
use tenkacloud_yaml::{Map, Yaml, parse, stringify};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep_until};

use crate::pattern;

/// Counts waiting clients too; overload drops only the newest connection.
const MAX_CONNECTIONS: usize = 32;
const ADMISSION: Duration = Duration::from_secs(20);
const AUDIT: Duration = Duration::from_secs(10);
const PROOF: Duration = Duration::from_secs(60);
/// How long nobody is accepted once this host cannot open another connection.
const PAUSE: Duration = Duration::from_millis(100);

static BINDING: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:127\.0\.0\.1|localhost):([0-9]+):([0-9]+)(?:/tcp)?$"));

/// Whether accepting failed for a reason that passes and says nothing about the environment: the
/// host has no descriptor left at this moment, or the client is gone.
fn passes(error: &io::Error) -> bool {
    let shortage = [Errno::MFILE, Errno::NFILE, Errno::NOBUFS, Errno::NOMEM];
    error.kind() == io::ErrorKind::ConnectionAborted
        || Errno::from_io_error(error).is_some_and(|errno| shortage.contains(&errno))
}

fn internal(networks: &Map, name: &str) -> bool {
    let network = networks.get(name);
    let flag = network.and_then(|network| network.as_map()?.get("internal"));
    matches!(flag, Some(Yaml::Bool(true)))
}

/// Moves the ports of services that only internal networks reach from Docker to this host.
/// Everything else, and a composition without internal networks, stays exactly as it is.
pub(crate) fn relay_compose(
    text: &str,
    plan: Option<&NetworkPlan>,
) -> Result<(String, Vec<RelayBinding>)> {
    let document = parse(text)?.value()?;
    let mut bindings = Vec::new();
    let section = |name: &str| match document.as_map()?.get(name) {
        Some(Yaml::Map(section)) => Some(section),
        _ => None,
    };
    let networks = section("networks").unwrap_or_default();
    if !networks.keys().iter().any(|name| internal(&networks, name)) {
        return Ok((text.to_owned(), bindings));
    }
    for (name, service) in section("services").unwrap_or_default().entries() {
        let Yaml::Map(service) = service else {
            continue;
        };
        let attached = match service.get("networks") {
            Some(Yaml::Seq(names)) => {
                let names = names.items().clone();
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            }
            Some(Yaml::Map(networks)) => networks.keys(),
            _ => vec!["default".to_owned()],
        };
        let egress = |network: &str| {
            plan.is_some_and(|plan| {
                let mut segments = plan.egress_segments.iter();
                segments.any(|egress| egress.segment.name == network && egress.service == name)
            })
        };
        let hidden = |network: &String| internal(&networks, network) || egress(network);
        if attached.is_empty() || !attached.iter().all(hidden) {
            continue;
        }
        if let Some(Yaml::Seq(ports)) = service.get("ports") {
            for port in ports.items().iter() {
                bindings.push(relay_binding(&name, port, &attached, &bindings)?);
            }
        }
        service.remove("ports");
    }
    let text = if bindings.is_empty() {
        text.to_owned()
    } else {
        stringify(&document)
    };
    Ok((text, bindings))
}

fn relay_binding(
    service: &str,
    port: &Yaml,
    networks: &[String],
    bindings: &[RelayBinding],
) -> Result<RelayBinding> {
    let Some(parts) = port.as_str().and_then(|port| BINDING.captures(port)) else {
        fail!("Internal transport requires a static loopback TCP binding.")
    };
    let number = |text: &str| text.parse::<u16>().ok().filter(|port| *port > 0);
    let (Some(host_port), Some(port)) = (number(&parts[1]), number(&parts[2])) else {
        fail!("Invalid internal transport ports.")
    };
    if bindings
        .iter()
        .any(|binding| binding.host_port == host_port)
    {
        fail!("Invalid internal transport ports.");
    }
    let mut networks = networks.to_vec();
    networks.sort_by(|left, right| js::locale_compare(left, right));
    Ok(RelayBinding {
        service: service.to_owned(),
        host_port,
        port,
        networks,
    })
}

type Resolve =
    dyn Fn(RelayBinding, Option<RelayTarget>) -> LocalBoxFuture<'static, Result<RelayTarget>>;

/// The transports of one environment. They carry bytes only to the container that was verified
/// when they opened; any doubt about it later ends them all.
pub(crate) struct LoopbackRelays {
    resolve: Box<Resolve>,
    /// Whether the environment is still entitled to these transports.
    current: Box<dyn Fn() -> bool>,
    failed: Box<dyn Fn(Fault)>,
    connections: Rc<Cell<usize>>,
    verified_at: Cell<Instant>,
    tasks: RefCell<JoinSet<()>>,
    closing: RefCell<Option<Shared<LocalBoxFuture<'static, ()>>>>,
}

/// One client, counted until it is gone.
struct Client {
    stream: TcpStream,
    expires: Instant,
    _slot: Slot,
}

struct Slot(Rc<Cell<usize>>);

impl Slot {
    fn take(connections: &Rc<Cell<usize>>) -> Option<Self> {
        if connections.get() >= MAX_CONNECTIONS {
            return None;
        }
        connections.set(connections.get() + 1);
        Some(Self(Rc::clone(connections)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

const REVOKED: &str = "Internal transport admission revoked.";

impl LoopbackRelays {
    pub fn new(
        resolve: Box<Resolve>,
        current: Box<dyn Fn() -> bool>,
        failed: Box<dyn Fn(Fault)>,
    ) -> Rc<Self> {
        Rc::new(Self {
            resolve,
            current,
            failed,
            connections: Rc::default(),
            verified_at: Cell::new(Instant::now()),
            tasks: RefCell::default(),
            closing: RefCell::default(),
        })
    }

    fn admitted(&self) -> bool {
        self.closing.borrow().is_none() && (self.current)()
    }

    /// Verifies every container, then opens its port.
    pub async fn listen(self: &Rc<Self>, bindings: Vec<RelayBinding>) -> Result<()> {
        let opened = self.open(bindings).await;
        if opened.is_err() {
            self.close().await;
        }
        opened
    }

    async fn open(self: &Rc<Self>, bindings: Vec<RelayBinding>) -> Result<()> {
        let mut targets = Vec::new();
        for binding in bindings {
            let target = (self.resolve)(binding.clone(), None).await?;
            if !self.admitted() {
                fail!("{REVOKED}");
            }
            let port = binding.host_port;
            let listener = TcpListener::bind(("127.0.0.1", port))
                .await
                .map_err(|error| {
                    Fault::internal(format!("Internal transport port {port} failed: {error}"))
                })?;
            if !self.admitted() {
                fail!("{REVOKED}");
            }
            targets.push((binding.clone(), target.clone()));
            self.spawn(Rc::clone(self).serve(listener, binding, target));
        }
        self.verified_at.set(Instant::now());
        self.spawn(Rc::clone(self).audit(targets));
        Ok(())
    }

    fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        let mut tasks = self.tasks.borrow_mut();
        while tasks.try_join_next().is_some() {}
        tasks.spawn_local(task);
    }

    /// Ownership checks share their workers with the network guard, so connection churn may cause
    /// at most one at a time. A client is admitted only by a check that began after it connected.
    async fn serve(
        self: Rc<Self>,
        listener: TcpListener,
        binding: RelayBinding,
        target: RelayTarget,
    ) {
        let mut waiting: Vec<Client> = Vec::new();
        let mut checked: Vec<Client> = Vec::new();
        let mut check: Option<LocalBoxFuture<'static, Result<RelayTarget>>> = None;
        let mut paused = Instant::now();
        loop {
            if check.is_none() && !waiting.is_empty() {
                checked = std::mem::take(&mut waiting);
                check = Some((self.resolve)(binding.clone(), Some(target.clone())));
            }
            let expiry = waiting
                .iter()
                .chain(&checked)
                .map(|client| client.expires)
                .min();
            let checking = async {
                match &mut check {
                    Some(check) => check.await,
                    None => pending().await,
                }
            };
            let expire = async {
                match expiry {
                    Some(expiry) => sleep_until(expiry).await,
                    None => pending().await,
                }
            };
            let accept = async {
                sleep_until(paused).await;
                listener.accept().await
            };
            tokio::select! {
                accepted = accept => match accepted {
                    Ok((stream, _)) => {
                        let slot = Slot::take(&self.connections).filter(|_| self.admitted());
                        if let Some(slot) = slot {
                            let expires = Instant::now() + ADMISSION;
                            waiting.push(Client { stream, expires, _slot: slot });
                        }
                    }
                    // The client waits, and so do those that come after it.
                    Err(error) if passes(&error) => paused = Instant::now() + PAUSE,
                    Err(error) => {
                        return self.fail(Fault::internal(format!("Internal transport failed: {error}")));
                    }
                },
                () = expire => {
                    let now = Instant::now();
                    waiting.retain(|client| client.expires > now);
                    checked.retain(|client| client.expires > now);
                }
                result = checking => {
                    check = None;
                    match result {
                        Ok(target) => {
                            for client in checked.drain(..) {
                                self.spawn(Rc::clone(&self).forward(client, target.clone()));
                            }
                        }
                        Err(fault) => return self.fail(fault),
                    }
                }
            }
        }
    }

    async fn forward(self: Rc<Self>, mut client: Client, target: RelayTarget) {
        let Ok(mut upstream) = TcpStream::connect((target.host.as_str(), target.port)).await else {
            return;
        };
        if self.admitted() {
            // A broken connection concerns only its two ends, which close with this task.
            let _ = copy_bidirectional(&mut client.stream, &mut upstream).await;
        }
    }

    async fn audit(self: Rc<Self>, targets: Vec<(RelayBinding, RelayTarget)>) {
        let mut ticks = interval_at(Instant::now() + AUDIT, AUDIT);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            let verify = async {
                for (binding, target) in &targets {
                    (self.resolve)(binding.clone(), Some(target.clone())).await?;
                }
                Ok(())
            };
            let expired = |_| Fault::internal("Internal transport ownership proof expired.");
            let verified = tokio::time::timeout_at(self.verified_at.get() + PROOF, verify).await;
            match verified.map_err(expired).flatten() {
                Ok(()) => self.verified_at.set(Instant::now()),
                Err(fault) => return self.fail(fault),
            }
        }
    }

    fn fail(&self, fault: Fault) {
        if self.closing.borrow().is_none() {
            drop(self.close());
            (self.failed)(fault);
        }
    }

    /// Ends every connection at once; the result resolves when the ports are free again.
    pub fn close(&self) -> Shared<LocalBoxFuture<'static, ()>> {
        let mut closing = self.closing.borrow_mut();
        let closing = closing.get_or_insert_with(|| {
            let mut tasks = std::mem::take(&mut *self.tasks.borrow_mut());
            tasks.abort_all();
            async move { while tasks.join_next().await.is_some() {} }
                .boxed_local()
                .shared()
        });
        closing.clone()
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Semaphore;
    use tokio::task::LocalSet;

    use super::*;

    const COMPOSE: &str = "networks:\n  inside: { internal: true }\n  egress-web: { internal: false }\n  open: {}\nservices:\n  web:\n    networks: [inside, egress-web]\n    ports: ['127.0.0.1:20001:80']\n  shell:\n    networks: { inside: {} }\n    ports: ['localhost:20002:81/tcp']\n  public:\n    networks: [inside, open]\n    ports: ['127.0.0.1:20003:82']\n";

    #[test]
    fn only_services_behind_internal_networks_lose_their_published_ports() {
        let (text, bindings) = relay_compose(COMPOSE, None).unwrap();
        // `egress-web` is internal only as far as a plan says so.
        assert_eq!(bindings.len(), 1);
        let shell = RelayBinding {
            service: "shell".into(),
            host_port: 20002,
            port: 81,
            networks: vec!["inside".into()],
        };
        assert_eq!(bindings[0], shell);
        assert!(text.contains("20001") && text.contains("20003") && !text.contains("20002"));
        let open = COMPOSE.replace("internal: true", "internal: false");
        assert_eq!(relay_compose(&open, None).unwrap(), (open.clone(), vec![]));
        for port in [
            "0.0.0.0:1:1",
            "127.0.0.1:0:1",
            "127.0.0.1:70000:1",
            "127.0.0.1:1:1/udp",
        ] {
            let text = COMPOSE.replace("localhost:20002:81/tcp", port);
            assert!(relay_compose(&text, None).is_err(), "{port}");
        }
    }

    struct Fixture {
        relays: Rc<LoopbackRelays>,
        port: u16,
        /// Checks wait for a permit each.
        checks: Rc<Semaphore>,
        started: Rc<Cell<usize>>,
        failure: Rc<RefCell<Option<Fault>>>,
        current: Rc<Cell<bool>>,
        valid: Rc<Cell<bool>>,
    }

    /// A relay to an echo server that answers once its client has finished sending.
    async fn fixture() -> Fixture {
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = echo.local_addr().unwrap();
        tokio::task::spawn_local(async move {
            while let Ok((mut stream, _)) = echo.accept().await {
                tokio::task::spawn_local(async move {
                    let mut received = Vec::new();
                    let _ = stream.read_to_end(&mut received).await;
                    let _ = stream.write_all(&received).await;
                });
            }
        });
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let checks = Rc::new(Semaphore::new(1));
        let (started, failure) = (Rc::new(Cell::new(0)), Rc::new(RefCell::new(None)));
        let (current, valid) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(true)));
        let resolve = {
            let (checks, started, valid) =
                (Rc::clone(&checks), Rc::clone(&started), Rc::clone(&valid));
            move |_: RelayBinding, _: Option<RelayTarget>| {
                let (checks, valid) = (Rc::clone(&checks), Rc::clone(&valid));
                started.set(started.get() + 1);
                async move {
                    checks.acquire().await.unwrap().forget();
                    if !valid.get() {
                        fail!("Internal service generation changed.");
                    }
                    Ok(RelayTarget {
                        host: target.ip().to_string(),
                        port: target.port(),
                        identity: "one".into(),
                    })
                }
                .boxed_local()
            }
        };
        let failed = Rc::clone(&failure);
        let allowed = Rc::clone(&current);
        let relays = LoopbackRelays::new(
            Box::new(resolve),
            Box::new(move || allowed.get()),
            Box::new(move |fault| *failed.borrow_mut() = Some(fault)),
        );
        let binding = RelayBinding {
            service: "app".into(),
            host_port: port,
            port: 80,
            networks: vec!["inside".into()],
        };
        relays.listen(vec![binding]).await.unwrap();
        Fixture {
            relays,
            port,
            checks,
            started,
            failure,
            current,
            valid,
        }
    }

    impl Fixture {
        async fn connect(&self) -> TcpStream {
            TcpStream::connect(("127.0.0.1", self.port)).await.unwrap()
        }
        async fn settle(&self) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn exchange(mut stream: TcpStream) -> String {
        stream.write_all(b"hello").await.unwrap();
        stream.shutdown().await.unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer).await;
        answer
    }

    #[tokio::test]
    async fn bytes_pass_both_ways_after_one_side_finishes() {
        let test = async {
            let relay = fixture().await;
            relay.checks.add_permits(1);
            assert_eq!(exchange(relay.connect().await).await, "hello");
            relay.relays.close().await;
            assert!(TcpStream::connect(("127.0.0.1", relay.port)).await.is_err());
            assert!(relay.failure.borrow().is_none());
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn waiting_clients_share_the_next_check_and_overload_drops_only_new_ones() {
        let test = async {
            let relay = fixture().await;
            assert_eq!(relay.started.get(), 1);
            let mut clients = vec![relay.connect().await];
            relay.settle().await;
            for _ in 1..MAX_CONNECTIONS {
                clients.push(relay.connect().await);
            }
            relay.settle().await;
            // The first client's check has begun; the others need one that begins later.
            assert_eq!(relay.started.get(), 2);
            assert_eq!(exchange(relay.connect().await).await, "");
            relay.checks.add_permits(2);
            for client in clients {
                assert_eq!(exchange(client).await, "hello");
            }
            assert_eq!(relay.started.get(), 3);
            relay.settle().await;
            assert_eq!(relay.relays.connections.get(), 0);
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn a_changed_container_ends_every_transport() {
        let test = async {
            let relay = fixture().await;
            relay.checks.add_permits(1);
            let mut open = relay.connect().await;
            open.write_all(b"x").await.unwrap();
            relay.settle().await;
            relay.valid.set(false);
            relay.checks.add_permits(1);
            assert_eq!(exchange(relay.connect().await).await, "");
            assert_eq!(open.read(&mut [0; 8]).await.unwrap_or(0), 0);
            let failure = relay.failure.borrow().clone().unwrap().to_string();
            assert_eq!(failure, "Internal service generation changed.");
        };
        LocalSet::new().run_until(test).await;
    }

    #[test]
    fn an_environment_outlives_a_moment_without_descriptors() {
        for errno in [Errno::MFILE, Errno::NFILE, Errno::CONNABORTED] {
            assert!(passes(&errno.into()), "{errno}");
        }
        assert!(!passes(&Errno::BADF.into()));
    }

    #[tokio::test]
    async fn a_revoked_environment_accepts_nobody() {
        let test = async {
            let relay = fixture().await;
            relay.current.set(false);
            assert_eq!(exchange(relay.connect().await).await, "");
            assert_eq!(relay.started.get(), 1);
        };
        LocalSet::new().run_until(test).await;
    }
}
