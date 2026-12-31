//! What a release executable carries: both web interfaces, the API reference, a problem catalog and
//! TenkaCloudSimulator.

use std::borrow::Cow;
use std::io::Read;
use std::rc::Rc;

use flate2::read::GzDecoder;

use crate::bundled::Simulator;
use crate::http::web::WebFiles;

/// A selection, and the editions it names.
#[derive(Clone, Copy)]
pub struct Catalog {
    pub selection: &'static str,
    pub archive: &'static [u8],
}

#[derive(Clone)]
pub struct Assets {
    pub web: Rc<dyn WebFiles>,
    pub catalog: Catalog,
}

include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

impl Assets {
    /// `None` when this executable was compiled without them.
    pub fn embedded() -> Option<Self> {
        CATALOG.map(|catalog| Self {
            web: Rc::new(Embedded),
            catalog,
        })
    }
}

/// `None` when this executable was compiled without it.
pub fn simulator() -> Option<&'static Simulator> {
    SIMULATOR.as_ref()
}

pub fn rust_simulator() -> Option<&'static Simulator> {
    RUST_SIMULATOR.as_ref()
}

struct Embedded;

fn embedded(path: &str) -> Option<&'static [u8]> {
    let found = WEB.binary_search_by(|(name, _)| (*name).cmp(path)).ok()?;
    Some(WEB[found].1)
}

impl WebFiles for Embedded {
    fn names(&self) -> Vec<String> {
        WEB.iter().map(|(name, _)| (*name).to_owned()).collect()
    }
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        let mut content = Vec::new();
        GzDecoder::new(embedded(path)?)
            .read_to_end(&mut content)
            .ok()?;
        Some(Cow::Owned(content))
    }
    fn packed(&self, path: &str) -> Option<&'static [u8]> {
        embedded(path)
    }
}
