//! The pages that the executable serves: the one of organizers and the one of participants.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use flate2::Compression;
use flate2::write::GzEncoder;

use crate::{Built, javascript, parts, wasm};

/// Where `rust/crates/console/src/purpose/meaning.rs` looks for the worker.
const MEANING: &str = "assets/meaning";
/// What turns texts into numbers there.
const LANGUAGE_MODEL: [&str; 3] = [
    "@huggingface/transformers",
    "onnxruntime-common",
    "onnxruntime-web",
];
/// AWS Lambda sends no file of more than 6 MB, in an encoding that takes a third more.
const LARGEST_PART: usize = 4_000_000;
/// The viewer for the description of the API.
const API_REFERENCE: [&str; 2] = ["swagger-ui-bundle.js", "swagger-ui.css"];

/// Builds both into `.tenkacloud/host-build`. In a `summary`, the compiler's report is shown only if
/// it fails.
pub fn build(root: &Path, summary: bool) -> Built<()> {
    let directory = root.join(".tenkacloud/host-build");
    let console = |output: &Path| {
        wasm::build("console", output, summary)?;
        build_meaning(root, output)
    };
    step(1, "host console", summary, || {
        console(&directory.join("application-admin-console"))
    })?;
    step(2, "participant portal", summary, || {
        wasm::build("portal", &directory.join("participant-portal"), summary)
    })?;
    let reference = directory.join("api-docs");
    fs::create_dir_all(&reference)?;
    for file in API_REFERENCE {
        let viewer = parts::modules(root, &["swagger-ui-dist"])?.join("swagger-ui-dist");
        fs::copy(viewer.join(file), reference.join(file))?;
    }
    Ok(())
}

fn step(number: usize, title: &str, summary: bool, build: impl FnOnce() -> Built<()>) -> Built<()> {
    let started = Instant::now();
    if summary {
        println!("Building the {title} ({number}/2)...");
    }
    build()?;
    if summary {
        println!(
            "Built the {title} in {:.1}s.",
            started.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

/// Adds to the organizers' page what finds problems by their meaning, in the browser.
fn build_meaning(root: &Path, output: &Path) -> Built<()> {
    let place = output.join(MEANING);
    // The library is built for exactly the version that it names.
    let program = "onnxruntime-web/dist/ort-wasm-simd-threaded.asyncify.wasm";
    let program = parts::modules(root, &LANGUAGE_MODEL)?.join(program);
    // Cloudflare serves no file of more than 25 MiB, and this one shrinks to a quarter.
    let mut packed = GzEncoder::new(Vec::new(), Compression::best());
    packed.write_all(&fs::read(program)?)?;
    let packed = packed.finish()?;
    let parts = packed.chunks(LARGEST_PART);
    let metafile = javascript::bundle(
        root,
        &LANGUAGE_MODEL,
        &[
            "rust/crates/console/js/meaning.js".to_owned(),
            format!("--define:PARTS={}", parts.len()),
            format!("--outfile={}", place.join("worker.js").display()),
        ],
    )?;
    javascript::write_licenses(output, &metafile)?;
    for (number, part) in parts.enumerate() {
        fs::write(place.join(format!("onnxruntime.{number}.wasm.gz")), part)?;
    }
    Ok(())
}
