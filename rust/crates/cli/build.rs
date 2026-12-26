//! Embeds the built web interfaces and the catalog they were built from.
//!
//! `TENKACLOUD_ASSETS` names the generated `.tenkacloud` directory of a checkout whose interfaces
//! are built. Without it the executable has no interfaces and says so instead of starting.
//! `TENKACLOUD_WORKER` names what `tenkacloud-build` wrote. Only an executable that carries
//! it can host on Cloudflare Workers.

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
const API_REFERENCE: [&str; 2] = ["swagger-ui-bundle.js", "swagger-ui.css"];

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
    let selection = store.selection_text()?;
    let built = interfaces.join("catalog-selection.json");
    println!("cargo:rerun-if-changed={}", built.display());
    if fs::read_to_string(&built)? != selection {
        return Err(
            "The selected catalog differs from the built interfaces; run `make build` first."
                .into(),
        );
    }
    for application in APPLICATIONS {
        output.add_directory(application, &interfaces.join(application))?;
    }
    if let Some(worker) = directory("TENKACLOUD_WORKER")? {
        output.add_directory("worker", &worker)?;
    }
    let reference = assets.join("../node_modules/swagger-ui-dist");
    for file in API_REFERENCE {
        output.add(format!("api-docs/{file}"), &reference.join(file))?;
    }
    let (selected, archive) = (
        output.directory.join("catalog.json"),
        output.directory.join("catalog.tar.gz"),
    );
    fs::write(&selected, selection)?;
    fs::write(&archive, store.build_archive()?)?;
    Ok(Some((selected, archive)))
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
    fs::write(output.directory.join("embedded.rs"), source)?;
    Ok(())
}
