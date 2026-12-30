//! Local launch and play permissions.

pub(crate) struct Opening {
    pub digest: String,
    pub until: i64,
    pub version: i64,
}

impl Opening {
    pub fn redeem(&self, digest: &str, now: i64) -> Option<i64> {
        (now < self.until && crate::js::same_digest(digest, &self.digest)).then_some(self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_expires_on_the_tenth_minute() {
        let digest = crate::js::sha256_hex("test");
        let opening = Opening {
            digest: digest.clone(),
            until: 600_000,
            version: 5,
        };
        assert_eq!(opening.redeem(&digest, 599_999), Some(5));
        assert_eq!(opening.redeem(&digest, 600_000), None);
        assert_eq!(opening.redeem(&crate::js::sha256_hex("wrong"), 0), None);
    }
}
