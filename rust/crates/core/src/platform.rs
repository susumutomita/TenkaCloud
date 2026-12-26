//! Everything the rules need from the machine that runs them.

use futures_util::future::LocalBoxFuture;

pub trait Platform {
    /// Unix milliseconds.
    fn now(&self) -> i64;
    /// Fills `out` from a cryptographically secure source.
    fn random(&self, out: &mut [u8]);
    /// The host terminal; never shown to participants.
    fn log(&self, message: &str);
    /// Runs accepted background work on this host's single thread.
    fn spawn(&self, task: LocalBoxFuture<'static, ()>);
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()>;
    /// Whether every port is currently unbound on `host`.
    fn ports_free(&self, ports: Vec<u16>, host: String) -> LocalBoxFuture<'static, bool>;
}

pub fn random_token(platform: &dyn Platform) -> String {
    use base64::Engine;
    let mut bytes = [0_u8; 32];
    platform.random(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A ULID-shaped identifier: 48-bit milliseconds followed by 80 random bits.
pub fn identifier(platform: &dyn Platform, now: i64) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut bytes = [0_u8; 10];
    platform.random(&mut bytes);
    let mut value = u128::from(now.clamp(0, 0xffff_ffff_ffff) as u64);
    for byte in bytes {
        value = (value << 8) | u128::from(byte);
    }
    let mut result = [0_u8; 26];
    for slot in result.iter_mut().rev() {
        *slot = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// Uniform in `0..bound`, without modulo bias.
pub fn random_below(platform: &dyn Platform, bound: u32) -> u32 {
    let zone = u32::MAX - (u32::MAX % bound);
    loop {
        let mut bytes = [0_u8; 4];
        platform.random(&mut bytes);
        let value = u32::from_le_bytes(bytes);
        if value < zone {
            return value % bound;
        }
    }
}
