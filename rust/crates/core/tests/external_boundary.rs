//! Keep the scoreboard projection independent of the host and the wire format.
//! The fixture below the test module boundary uses JSON to represent stored input.
#[test]
fn external_projection_only_uses_values() {
    let (source, _) = include_str!("../src/external.rs")
        .split_once("#[cfg(test)]\nmod tests")
        .expect("projection and its fixtures");
    for word in source.split(|c: char| !c.is_alphanumeric() && c != '_') {
        assert!(
            !matches!(
                word,
                "db" | "store"
                    | "HostStore"
                    | "SqlDatabase"
                    | "LocalDatabase"
                    | "HostingDomain"
                    | "Platform"
                    | "platform"
                    | "SystemTime"
                    | "Instant"
                    | "chrono"
                    | "getrandom"
                    | "RuntimeEngine"
                    | "serde_json"
                    | "fs"
                    | "File"
                    | "net"
                    | "io"
                    | "time"
                    | "http"
                    | "reqwest"
                    | "tokio"
                    | "process"
                    | "env"
                    | "include_bytes"
                    | "include_str"
            ),
            "external projection depends on {word}"
        );
    }
}
