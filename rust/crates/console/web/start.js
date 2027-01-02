// The page may run no script of its own, so this file starts the module.
import { begin } from "./begin.js";

async function load() {
  const { default: start } = await import("./console.js");
  await start({ module_or_path: new URL("./console_bg.wasm", import.meta.url) });
}

begin(load, "tenkacloud.application-admin.locale");
