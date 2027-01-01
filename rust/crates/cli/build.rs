//! Embeds the built web interfaces and the selected problem catalog.
//!
//! `TENKACLOUD_ASSETS` names the generated `.tenkacloud` directory of a checkout whose interfaces
//! are built. Without it the executable has no interfaces and says so instead of starting.
//! `TENKACLOUD_WORKER` names what `tenkacloud-build` wrote. Only an executable that carries
//! it can host on Cloudflare Workers.
//! `TENKACLOUD_SIMULATOR` names where `tenkacloud-build simulator` put a release of
//! TenkaCloudSimulator. An executable without it needs `--simulator-binary` for AWS exercises.

use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use tenkacloud_catalog::CatalogStore;

type Built<T> = Result<T, Box<dyn Error>>;

const APPLICATIONS: [&str; 2] = ["application-admin-console", "participant-portal"];

struct Output {
    directory: PathBuf,
    entries: Vec<(String, PathBuf)>,
}

impl Output {
    fn add(&mut self, name: String, source: &Path) -> Built<()> {
        println!("cargo:rerun-if-changed={}", source.display());
        let packed = self.directory.join(format!("{}.gz", self.entries.len()));
        let mut encoder = GzEncoder::new(fs::File::create(&packed)?, Compression::best());
        encoder.write_all(&fs::read(source)?)?;
        encoder.finish()?;
        self.entries.push((name, packed));
        Ok(())
    }

    fn add_directory(&mut self, name: &str, source: &Path) -> Built<()> {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let child = entry.file_name();
            let child = child.to_str().ok_or("An asset has no UTF-8 name.")?;
            let (name, path) = (format!("{name}/{child}"), entry.path());
            if entry.file_type()?.is_dir() {
                self.add_directory(&name, &path)?;
            } else {
                self.add(name, &path)?;
            }
        }
        Ok(())
    }
}

/// The directory that an environment variable names, if it names one.
fn directory(variable: &str) -> Built<Option<PathBuf>> {
    println!("cargo:rerun-if-env-changed={variable}");
    let named = std::env::var_os(variable).filter(|path| !path.is_empty());
    Ok(named.map(std::path::absolute).transpose()?)
}

/// What a release carries.
fn embed(assets: &Path, output: &mut Output) -> Built<Option<(PathBuf, PathBuf)>> {
    let interfaces = assets.join("host-build");
    let store = CatalogStore::at(&assets.join("catalog-store"))?;
    println!(
        "cargo:rerun-if-changed={}",
        store.selection_path().display()
    );
    let selection = store.selection_text()?;
    for application in APPLICATIONS {
        output.add_directory(application, &interfaces.join(application))?;
    }
    if let Some(worker) = directory("TENKACLOUD_WORKER")? {
        output.add_directory("worker", &worker)?;
    }
    output.add_directory("api-docs", &interfaces.join("api-docs"))?;
    let (selected, archive) = (
        output.directory.join("catalog.json"),
        output.directory.join("catalog.tar.gz"),
    );
    fs::write(&selected, selection)?;
    fs::write(&archive, store.build_archive()?)?;
    Ok(Some((selected, archive)))
}

/// The release of the Simulator, as `Option<Simulator>`.
fn simulator(rust: bool) -> Built<String> {
    let Some(directory) = directory("TENKACLOUD_SIMULATOR")? else {
        return Ok("None".into());
    };
    let (release, mut packed) = (
        directory.join("release.json"),
        directory.join("simulator.gz"),
    );
    println!("cargo:rerun-if-changed={}", release.display());
    let release: serde_json::Value = serde_json::from_slice(&fs::read(release)?)?;
    let named = |name: &str| release[name].as_str().ok_or("The release has no name.");
    let version = named("version")?;
    let sha256 = if rust {
        if release["rustSha256"].is_null() {
            return Ok("None".into());
        }
        packed = directory.join("rust/simulator.gz");
        named("rustSha256")?
    } else {
        named("sha256")?
    };
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid Simulator checksum".into());
    }
    println!("cargo:rerun-if-changed={}", packed.display());
    Ok(format!(
        "Some(Simulator {{ version: {version:?}, sha256: {sha256:?}, packed: include_bytes!({packed:?}) }})"
    ))
}

fn main() -> Built<()> {
    let mut output = Output {
        directory: std::env::var_os("OUT_DIR").ok_or("No OUT_DIR")?.into(),
        entries: Vec::new(),
    };
    let catalog = match directory("TENKACLOUD_ASSETS")? {
        Some(assets) => embed(&assets, &mut output)?,
        None => None,
    };
    output.entries.sort();
    let mut source = String::from("static WEB: &[(&str, &[u8])] = &[\n");
    for (name, packed) in &output.entries {
        writeln!(source, "({name:?}, include_bytes!({packed:?})),")?;
    }
    source.push_str("];\nstatic CATALOG: Option<Catalog> = ");
    match catalog {
        Some((selection, archive)) => writeln!(
            source,
            "Some(Catalog {{ selection: include_str!({selection:?}), archive: include_bytes!({archive:?}) }});"
        )?,
        None => source.push_str("None;\n"),
    }
    writeln!(
        source,
        "static SIMULATOR: Option<Simulator> = {};",
        simulator(false)?
    )?;
    writeln!(
        source,
        "static RUST_SIMULATOR: Option<Simulator> = {};",
        simulator(true)?
    )?;
    fs::write(output.directory.join("embedded.rs"), source)?;
    Ok(())
}
