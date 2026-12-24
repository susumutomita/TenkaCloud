//! What the guard reads from the machine without running a command.

use std::net::IpAddr;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use tenkacloud_core::error::{Fault, Result};

/// One address of a running host interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub address: IpAddr,
    /// Absent when the kernel reports no contiguous netmask.
    pub prefix: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockerSocket {
    /// A real socket owned by root, not a file another user could have planted.
    pub trusted: bool,
    pub inode: u64,
}

pub trait HostView: Send + Sync {
    /// Whether competition networks can exist here at all.
    fn is_linux(&self) -> bool;
    fn is_root(&self) -> bool;
    /// Unix milliseconds.
    fn now(&self) -> i64;
    /// The user's `DOCKER_HOST`, when it is not empty.
    fn docker_host(&self) -> Option<String>;
    fn docker_socket(&self) -> Result<DockerSocket>;
    fn read(&self, path: &str) -> Result<String>;
    fn read_link(&self, path: &str) -> Result<String>;
    fn exists(&self, path: &str) -> bool;
    fn interfaces(&self) -> Result<Vec<InterfaceAddress>>;
}

pub struct NativeHost;

fn failure(path: &str, error: &std::io::Error) -> Fault {
    Fault::internal(format!("Cannot inspect {path}: {error}"))
}

impl HostView for NativeHost {
    fn is_linux(&self) -> bool {
        cfg!(target_os = "linux")
    }
    fn is_root(&self) -> bool {
        nix::unistd::getuid().is_root()
    }
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64)
    }
    fn docker_host(&self) -> Option<String> {
        std::env::var("DOCKER_HOST")
            .ok()
            .filter(|host| !host.is_empty())
    }
    fn docker_socket(&self) -> Result<DockerSocket> {
        let path = "/var/run/docker.sock";
        let socket = std::fs::metadata(path).map_err(|error| failure(path, &error))?;
        Ok(DockerSocket {
            trusted: socket.file_type().is_socket() && socket.uid() == 0,
            inode: socket.ino(),
        })
    }
    fn read(&self, path: &str) -> Result<String> {
        std::fs::read_to_string(path).map_err(|error| failure(path, &error))
    }
    fn read_link(&self, path: &str) -> Result<String> {
        let link = std::fs::read_link(path).map_err(|error| failure(path, &error))?;
        Ok(link.to_string_lossy().into_owned())
    }
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn interfaces(&self) -> Result<Vec<InterfaceAddress>> {
        use nix::net::if_::InterfaceFlags;
        let entries = nix::ifaddrs::getifaddrs().map_err(|error| {
            Fault::internal(format!("Host interface inventory is unavailable: {error}"))
        })?;
        let up = InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING;
        let ip = |address: Option<nix::sys::socket::SockaddrStorage>| {
            let address = address?;
            let v4 = address.as_sockaddr_in().map(|v4| IpAddr::V4(v4.ip()));
            v4.or_else(|| address.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip())))
        };
        Ok(entries
            .filter(|entry| entry.flags.contains(up))
            .filter_map(|entry| {
                Some(InterfaceAddress {
                    address: ip(entry.address)?,
                    prefix: ip(entry.netmask).and_then(prefix),
                })
            })
            .collect())
    }
}

fn prefix(netmask: IpAddr) -> Option<u8> {
    let (ones, contiguous) = match netmask {
        IpAddr::V4(mask) => (mask.to_bits().count_ones(), mask.to_bits().leading_ones()),
        IpAddr::V6(mask) => (mask.to_bits().count_ones(), mask.to_bits().leading_ones()),
    };
    (ones == contiguous)
        .then(|| u8::try_from(ones).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_inventory_lists_loopback_with_its_prefix() {
        let interfaces = NativeHost.interfaces().expect("inventory");
        let loopback = interfaces
            .iter()
            .find(|entry| entry.address == IpAddr::from([127, 0, 0, 1]));
        assert_eq!(loopback.and_then(|entry| entry.prefix), Some(8));
        assert_eq!(prefix(IpAddr::from([255, 0, 255, 0])), None);
    }
}
