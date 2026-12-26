//! What a release executable carries: both web interfaces, the API reference and the problem
//! catalog the interfaces were built from.

use std::borrow::Cow;
use std::io::Read;
use std::rc::Rc;

use flate2::read::GzDecoder;

use crate::http::web::WebFiles;

/// The selection the interfaces show, and the editions it names.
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

struct Embedded;

impl WebFiles for Embedded {
    fn names(&self) -> Vec<String> {
        WEB.iter().map(|(name, _)| (*name).to_owned()).collect()
    }
    fn read(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        let found = WEB.binary_search_by(|(name, _)| (*name).cmp(path)).ok()?;
        let mut content = Vec::new();
        GzDecoder::new(WEB[found].1)
            .read_to_end(&mut content)
            .ok()?;
        Some(Cow::Owned(content))
    }
}
