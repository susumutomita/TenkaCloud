//! The clock, randomness and tasks of one local process.

use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::LocalBoxFuture;
use tenkacloud_core::platform::Platform;

use crate::output::warn;

/// Must run inside a `tokio::task::LocalSet`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalPlatform;

/// A failed entropy source leaves nothing safe to continue with.
#[expect(
    clippy::expect_used,
    reason = "no key or token may be derived without entropy"
)]
pub(crate) fn fill(out: &mut [u8]) {
    getrandom::fill(out).expect("The operating system's random source failed.");
}

fn bindable(port: u16, host: &str) -> bool {
    let addresses = (host, port).to_socket_addrs();
    addresses.is_ok_and(|addresses| {
        let addresses: Vec<SocketAddr> = addresses.collect();
        TcpListener::bind(addresses.as_slice()).is_ok()
    })
}

impl Platform for LocalPlatform {
    fn now(&self) -> i64 {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
    }
    fn random(&self, out: &mut [u8]) {
        fill(out);
    }
    fn log(&self, message: &str) {
        warn(message);
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, ports: Vec<u16>, host: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async move { ports.into_iter().all(|port| bindable(port, &host)) })
    }
}
