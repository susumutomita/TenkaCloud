//! One organization, served by this process among others.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::future::{Either, LocalBoxFuture, select};
use futures_util::stream::FuturesUnordered;
use tenkacloud_core::api::{ApiRequest, ApiResponse};
use tenkacloud_core::domain::{HostSettings, HostingDomain, prepare};
use tenkacloud_core::engine::{AccountConnection, Probe, RuntimeEngine};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_core::store::HostStore;
use tenkacloud_https::message::{Request, Response, Transport};
use tenkacloud_replica::{Archive, Effects, Lease, Remote, Replica, Work, close, serve};

/// How often the lease is renewed, well before it runs out.
const RENEW_MS: i64 = 10_000;

/// Twice as long as a lease outlives a process that is gone.
const CLOSING_MS: i64 = 60_000;

/// What a process offers to every organization that it serves.
#[derive(Clone)]
pub struct Machine {
    pub remote: Rc<dyn Remote>,
    pub platform: Rc<dyn Platform>,
    pub transport: Rc<dyn Transport>,
}

/// What an organization's runtimes are built from. Whatever they send waits until all that was
/// written before is durable.
pub struct Parts {
    pub store: Rc<HostStore>,
    pub platform: Rc<dyn Platform>,
    pub transport: Rc<dyn Transport>,
}

pub struct Runtimes {
    pub engine: Rc<dyn RuntimeEngine>,
    pub public_probe: Rc<dyn Probe>,
    pub account_connection: Option<Rc<dyn AccountConnection>>,
}

/// The process's own platform, except that a task begins once its cause is durable.
struct DurablePlatform {
    machine: Rc<dyn Platform>,
    effects: Rc<Effects>,
}

impl Platform for DurablePlatform {
    fn now(&self) -> i64 {
        self.machine.now()
    }
    fn random(&self, out: &mut [u8]) {
        self.machine.random(out);
    }
    fn log(&self, message: &str) {
        self.machine.log(message);
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        self.effects.spawn(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.machine.sleep(milliseconds)
    }
    fn ports_free(&self, ports: Vec<u16>, host: String) -> LocalBoxFuture<'static, bool> {
        self.machine.ports_free(ports, host)
    }
}

struct DurableTransport {
    machine: Rc<dyn Transport>,
    effects: Rc<Effects>,
}

#[async_trait(?Send)]
impl Transport for DurableTransport {
    async fn send(&self, request: Request) -> Result<Response> {
        self.effects.settled().await;
        self.machine.send(request).await
    }
    fn elapsed(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        self.machine.elapsed(milliseconds)
    }
}

type Tasks = Rc<RefCell<Vec<LocalBoxFuture<'static, ()>>>>;

pub struct Organization {
    replica: Rc<Replica>,
    effects: Rc<Effects>,
    platform: Rc<dyn Platform>,
    host: Rc<HostingDomain>,
}

impl Organization {
    /// The organization that `settings` name must exist in the shared database once the first
    /// request arrives.
    pub async fn open(
        machine: &Machine,
        settings: HostSettings,
        runtimes: impl AsyncFnOnce(&Parts) -> Result<Runtimes>,
    ) -> Result<Self> {
        let Some(name) = settings.tenant.clone() else {
            fail!("No organization was named.");
        };
        let mut store = None;
        let platform = Rc::clone(&machine.platform);
        let replica = Replica::new(
            Rc::clone(&machine.remote),
            Rc::clone(&platform),
            &name,
            |database| {
                let opened = HostStore::open_referring(database, &settings.master_key)?;
                prepare(&opened)?;
                store = Some(Rc::new(opened));
                Ok(())
            },
        )?;
        let store = store.ok_or_else(|| Fault::internal("The database was not prepared."))?;
        let effects = Rc::new(Effects::default());
        let parts = Parts {
            store,
            platform: Rc::new(DurablePlatform {
                machine: Rc::clone(&platform),
                effects: Rc::clone(&effects),
            }),
            transport: Rc::new(DurableTransport {
                machine: Rc::clone(&machine.transport),
                effects: Rc::clone(&effects),
            }),
        };
        let runtimes = runtimes(&parts).await?;
        let settings = HostSettings {
            account_connection: runtimes.account_connection,
            ..settings
        };
        let host = HostingDomain::new(
            parts.store,
            runtimes.engine,
            parts.platform,
            runtimes.public_probe,
            settings,
        )?;
        Ok(Self {
            replica: Rc::new(replica),
            effects,
            platform,
            host,
        })
    }

    /// The rules. Only [`Organization::run`] calls into them on the current rows.
    pub fn host(&self) -> &Rc<HostingDomain> {
        &self.host
    }

    /// Whether something accepted can be done now.
    pub fn waiting(&self) -> Result<bool> {
        self.host.waiting()
    }
    /// Whether this process still does, or never finished, what an [`Organization::attend`] began.
    pub fn attending(&self) -> bool {
        self.host.attending()
    }

    fn work(&self, lease: Option<Rc<Lease>>, tasks: &Tasks) -> Work {
        let tasks = Rc::clone(tasks);
        Work {
            replica: Rc::clone(&self.replica),
            effects: Rc::clone(&self.effects),
            lease,
            start: Rc::new(move |task| tasks.borrow_mut().push(task)),
        }
    }

    /// Has nobody serve the organization any more, once nobody is in the middle of its unfinished
    /// work. False if somebody still was after a minute. The organization has to be open.
    pub async fn close(&self) -> Result<bool> {
        let holder = self.replica.draw_name();
        let since = self.platform.now();
        while self.platform.now() - since < CLOSING_MS {
            if let Some(lease) = Lease::acquire(&self.replica, &holder).await? {
                return close(&self.replica, &lease).await;
            }
            self.platform.sleep(1000).await;
        }
        Ok(false)
    }
    /// Everything it stores, open or closed. `service` is the mark of the database. The host works
    /// on the same rows afterwards.
    pub async fn export(&self, service: &str) -> Result<Archive> {
        self.replica.export(service).await
    }
    /// Has the host work on the rows of `archive`, of which nothing is written anywhere.
    pub fn load(&self, archive: &Archive) -> Result<()> {
        self.replica.load(archive)
    }

    /// Runs `operation` on the current rows. It begins again if others changed them before what
    /// it wrote was durable.
    pub async fn run<'a, T, F: Future<Output = Result<T>> + 'a>(
        &'a self,
        operation: impl Fn(&'a HostingDomain) -> F,
    ) -> Result<T> {
        self.run_likely(false, operation).await
    }
    async fn run_likely<'a, T, F: Future<Output = Result<T>> + 'a>(
        &'a self,
        writes: bool,
        operation: impl Fn(&'a HostingDomain) -> F,
    ) -> Result<T> {
        let tasks = Tasks::default();
        let work = self.work(None, &tasks);
        let make = || Box::pin(operation(&self.host)) as Pin<Box<dyn Future<Output = Result<T>>>>;
        let answer = serve(&work, writes, make).await?;
        if !tasks.borrow().is_empty() {
            // The rows alone say what was accepted; a task would end with this request.
            return Err(Fault::internal("A request left work behind."));
        }
        answer
    }

    pub async fn admin(&self, request: ApiRequest) -> Result<ApiResponse> {
        self.run_likely(request.method != "GET", |host| host.admin(request.clone()))
            .await
    }
    pub async fn participant(&self, request: ApiRequest) -> Result<ApiResponse> {
        self.run_likely(request.method != "GET", |host| {
            host.participant(request.clone())
        })
        .await
    }

    /// Does the organization's unfinished work until nothing is left that happens by itself, or
    /// until `until`; then others go on from the stored rows. Returns at once when somebody else
    /// is doing it.
    pub async fn attend(&self, until: i64) -> Result<()> {
        let holder = self.replica.draw_name();
        let Some(lease) = Lease::acquire(&self.replica, &holder).await? else {
            return Ok(());
        };
        let lease = Rc::new(lease);
        let looked = self.look_after(&lease, until).await;
        let due = match &looked {
            Ok(due) => *due,
            Err(_) => Some(self.platform.now()),
        };
        lease.release(&self.replica, due).await?;
        looked?;
        self.replica.sweep().await
    }

    /// Returns when somebody has to look again.
    async fn look_after(&self, lease: &Rc<Lease>, until: i64) -> Result<Option<i64>> {
        let tasks = Tasks::default();
        let work = self.work(Some(Rc::clone(lease)), &tasks);
        let mut running = FuturesUnordered::new();
        let mut renewal = self.platform.now() + RENEW_MS;
        loop {
            let look = || -> Pin<Box<dyn Future<Output = Result<Option<i64>>>>> {
                Box::pin(async { self.host.reconcile() })
            };
            let next = serve(&work, false, look).await??;
            // What ended before this look is known to it.
            let mut ended = false;
            running.extend(tasks.take());
            let generation = self.replica.generation();
            loop {
                let now = self.platform.now();
                // Tasks that end together do not know of each other. Only this look does.
                let last = ended && running.is_empty() && self.replica.generation() != generation;
                if last && now < until {
                    break;
                }
                let idle = running.is_empty() && next.is_none_or(|next| next > until);
                if now >= until || idle {
                    let known = !ended && running.is_empty();
                    return Ok(if known { next } else { Some(now) });
                }
                if next.is_some_and(|next| next <= now) {
                    break;
                }
                if now >= renewal {
                    if !lease.renew(&self.replica).await? {
                        return Ok(next);
                    }
                    renewal = now + RENEW_MS;
                }
                let wake = next.unwrap_or(until).min(until).min(renewal);
                let pause = u64::try_from(wake - now).unwrap_or(0).max(1);
                let pause = self.platform.sleep(pause);
                if running.is_empty() {
                    pause.await;
                    continue;
                }
                if let Either::Left((Some(()), _)) = select(running.next(), pause).await {
                    ended = true;
                    running.extend(tasks.take());
                }
            }
        }
    }
}
