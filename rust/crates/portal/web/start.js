// The page may run no script of its own, so this file starts the module.
import { begin } from "./begin.js";

async function load() {
  const { default: start } = await import("./portal.js");
  await start({ module_or_path: new URL("./portal_bg.wasm", import.meta.url) });
}

begin(load, "tenkacloud.portal.locale");
