//! Address ranges as the retained plans and command outputs spell them.

use std::net::{IpAddr, Ipv4Addr};

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

/// An IPv4 network with an explicit prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ipv4Range {
    pub start: u64,
    pub end: u64,
    pub prefix: u8,
}

impl Ipv4Range {
    /// Accepts host bits, so callers that need an aligned network compare the text again.
    pub fn parse(cidr: &str) -> Result<Self> {
        let digits =
            |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let Some((address, prefix)) = cidr.split_once('/') else {
            fail!("Expected an IPv4 CIDR.");
        };
        let octets: Vec<&str> = address.split('.').collect();
        if octets.len() != 4 || !octets.iter().all(|octet| digits(octet)) || !digits(prefix) {
            fail!("Expected an IPv4 CIDR.");
        }
        let octets: Option<Vec<u64>> = octets
            .iter()
            .map(|octet| octet.parse().ok().filter(|octet| *octet <= 255))
            .collect();
        let (Some(octets), Some(prefix)) =
            (octets, prefix.parse().ok().filter(|prefix| *prefix <= 32))
        else {
            fail!("Invalid IPv4 CIDR.");
        };
        let address = octets.iter().fold(0, |value, octet| value * 256 + octet);
        let size = 1_u64 << (32 - u32::from(prefix));
        let start = address / size * size;
        Ok(Self {
            start,
            end: start + size - 1,
            prefix,
        })
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.start <= other.end && other.start <= self.end
    }
    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start && self.end >= other.end
    }
    pub fn is_private(self) -> bool {
        // 10.0.0.0/8, 172.16.0.0/12 and 192.168.0.0/16.
        let ranges = [(10, 0, 8), (172, 16, 12), (192, 168, 16)];
        ranges.iter().any(|(first, second, prefix)| {
            let start = (first * 256 + second) * 65_536;
            let allowed = Self {
                start,
                end: start + (1 << (32 - prefix)) - 1,
                prefix: *prefix,
            };
            allowed.contains(self)
        })
    }
}

/// `start` as dotted text; ranges never exceed 32 bits.
pub(crate) fn ipv4_text(value: u64) -> String {
    let [_, _, _, _, octets @ ..] = value.to_be_bytes();
    Ipv4Addr::from(octets).to_string()
}

/// `address` or `address/prefix`; a bare address is a host range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Block {
    pub address: IpAddr,
    pub prefix: u8,
}

impl Block {
    pub fn parse(text: &str) -> Option<Self> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().ok()?;
        let width = if address.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(prefix) if prefix.bytes().all(|byte| byte.is_ascii_digit()) => {
                prefix.parse().ok().filter(|prefix| *prefix <= width)?
            }
            Some(_) => return None,
            None => width,
        };
        Some(Self { address, prefix })
    }
    /// Whether `address` lies in this range; another family never does.
    pub fn contains(self, address: IpAddr) -> bool {
        let (width, left, right) = match (self.address, address) {
            (IpAddr::V4(left), IpAddr::V4(right)) => {
                (32, u128::from(left.to_bits()), u128::from(right.to_bits()))
            }
            (IpAddr::V6(left), IpAddr::V6(right)) => (128, left.to_bits(), right.to_bits()),
            _ => return false,
        };
        let shift = width - u32::from(self.prefix);
        (left ^ right).checked_shr(shift).unwrap_or(0) == 0
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.contains(other.address) || other.contains(self.address)
    }
}

/// One spelling per address, so that command output and plans compare as text.
pub(crate) fn canonical(address: &str) -> Option<String> {
    address
        .parse::<IpAddr>()
        .ok()
        .map(|address| address.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_reject_malformed_and_oversized_networks() {
        for cidr in [
            "10.0.0.0",
            "10.0.0/8",
            "10.0.0.0/",
            "a.0.0.0/8",
            "10.0.0.0/+8",
        ] {
            let error = Ipv4Range::parse(cidr).expect_err(cidr);
            assert_eq!(error.to_string(), "Expected an IPv4 CIDR.");
        }
        for cidr in ["256.0.0.0/8", "10.0.0.0/33"] {
            let error = Ipv4Range::parse(cidr).expect_err(cidr);
            assert_eq!(error.to_string(), "Invalid IPv4 CIDR.");
        }
        let private = |cidr| Ipv4Range::parse(cidr).expect("cidr").is_private();
        assert!(private("172.31.0.0/16") && private("192.168.1.0/24") && private("10.255.0.0/28"));
        assert!(!private("172.32.0.0/16") && !private("0.0.0.0/0") && !private("11.0.0.0/8"));
    }

    #[test]
    fn blocks_never_match_across_families() {
        let block = |text| Block::parse(text).expect("block");
        assert!(block("10.0.0.0/8").overlaps(block("10.20.0.0/28")));
        assert!(block("::/0").contains(IpAddr::from([0_u16; 8])));
        assert!(!block("::/0").contains(IpAddr::from([10, 0, 0, 1])));
        assert!(!block("10.0.0.1").overlaps(block("10.0.0.2")));
        assert_eq!(Block::parse("10.0.0.0/33"), None);
        assert_eq!(canonical("FD33:0:0::1").as_deref(), Some("fd33::1"));
    }
}
