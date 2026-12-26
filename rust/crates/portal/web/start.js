// The page may run no script of its own, so this file starts the module.
import start from "./portal.js";

start({ module_or_path: new URL("./portal_bg.wasm", import.meta.url) });
