//! What is written next to the compiled rules when the service is deployed.

use std::collections::BTreeMap;

use serde::Deserialize;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::sha256_hex;
use tenkacloud_core::model::Problem;

use crate::service::Catalog;

/// The behavior of the platform that the service is written and tested for.
pub const COMPATIBILITY_DATE: &str = "2026-12-01";

/// The module that holds the Battle plugins of `catalog`, each under the digest that events pin.
pub fn battle_module(catalog: &Catalog) -> Result<String> {
    #[derive(Deserialize)]
    struct Pinned {
        bundle: String,
        digest: String,
    }
    let mut bundles = BTreeMap::new();
    for Problem { definition, .. } in &catalog.battles {
        let pinned: Pinned = serde_json::from_str(definition)?;
        // A module is always strict, and the embedded engine of the local host decides by this.
        if sha256_hex(&pinned.bundle) != pinned.digest
            || !pinned.bundle.starts_with("\"use strict\";")
        {
            fail!("Invalid pinned coordination bundle.");
        }
        bundles.insert(pinned.digest, pinned.bundle);
    }
    let mut module = String::from("export default {\n");
    for (digest, bundle) in bundles {
        module.push_str(&format!(
            "\"{digest}\": function (exports, require, module) {{{bundle}\n}},\n"
        ));
    }
    module.push_str("};\n");
    Ok(module)
}
