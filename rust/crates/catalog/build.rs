//! Exposes the platform version that SDK packs declare compatibility with.

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let path = "../../../package.json";
    println!("cargo:rerun-if-changed={path}");
    let package: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let version = package["version"]
        .as_str()
        .ok_or("package.json has no version")?;
    println!("cargo:rustc-env=TENKACLOUD_VERSION={version}");
    Ok(())
}
