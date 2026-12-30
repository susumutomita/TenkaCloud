//! Check every source file below rules, including new modules.
use std::{fs, path::Path};

fn check(path: &Path) {
    for entry in fs::read_dir(path).expect("rule directory") {
        let file = entry.expect("rule entry").path();
        if file.is_dir() {
            check(&file);
            continue;
        }
        if file.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let source = fs::read_to_string(&file).expect("rule source");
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
                ),
                "{} depends on {word}",
                file.display()
            );
        }
    }
}

#[test]
fn rules_have_no_database_clock_runtime_or_wire_format() {
    check(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/rules")
            .as_path(),
    );
}
