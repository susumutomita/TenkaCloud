// The page may run no script of its own, so this file starts the module.
import start from "./console.js";

start({ module_or_path: new URL("./console_bg.wasm", import.meta.url) });
