mod translations;
use serde_json::{Map, Value};
use std::{env, fs, path::Path};
use translations::{collect, read};

fn main() {
    let mut apps = Map::new();
    println!("cargo:rerun-if-changed=translations.rs");
    println!("cargo:rerun-if-changed=locales");
    for (app, storage) in [
        ("portal", "tenkacloud.portal.locale"),
        ("console", "tenkacloud.application-admin.locale"),
    ] {
        let dir = Path::new("..").join(app).join("locales");
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut ready = Map::new();
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|s| s != "json") {
                continue;
            }
            let code = path.file_stem().unwrap().to_str().unwrap();
            if matches!(code, "en" | "ja") {
                continue;
            }
            let mut complete = true;
            let mut texts = Map::new();
            for root in [Path::new("locales"), &dir] {
                collect(
                    &read(&root.join("en.json")),
                    &read(&root.join(format!("{code}.json"))),
                    "",
                    &mut texts,
                    &mut |_, _| complete = false,
                );
            }
            if complete {
                ready.insert(code.into(), texts.into());
            }
        }
        apps.insert(storage.into(), ready.into());
    }
    let out = env::var_os("OUT_DIR").unwrap();
    fs::write(
        Path::new(&out).join("languages.json"),
        Value::Object(apps).to_string(),
    )
    .unwrap();
}
