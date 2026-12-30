// Loaded by the host worker only when a function is first invoked.
import init, { Library } from "./wasi.js";

async function prepare() {
  const sizes = await fetch(new URL("size.json", import.meta.url));
  if (!sizes.ok) throw new Error(`Could not load Python size (${sizes.status}).`);
  const total = await sizes.json();
  let received = 0;
  self.postMessage({ python: { received, total } });
  const controller = new AbortController();
  const download = async (file) => {
    const response = await fetch(new URL(file, import.meta.url), { signal: controller.signal });
    if (!response.ok) throw new Error(`Could not load ${file} (${response.status}).`);
    return response.body.pipeThrough(
      new TransformStream({
        transform(part, stream) {
          received += part.byteLength;
          self.postMessage({ python: { received, total } });
          stream.enqueue(part);
        },
      }),
    );
  };
  const bytes = async (file) => new Response(await download(file)).arrayBuffer();
  const interpreter = async () => {
    const packed = await download("python.wasm.gz");
    const body = packed.pipeThrough(new DecompressionStream("gzip"));
    const headers = { "Content-Type": "application/wasm" };
    return WebAssembly.compileStreaming(new Response(body, { headers }));
  };
  try {
    const [module, wasi, archive] = await Promise.all([
      interpreter(),
      bytes("wasi_bg.wasm"),
      bytes("library.zip"),
    ]);
    await init({ module_or_path: wasi });
    const files = new Library(new Uint8Array(archive));
    return {
      call(code, event, settings, ask) {
        const run = files.begin(code, event, settings, ask);
        try {
          return invoke(module, run);
        } finally {
          run.free();
        }
      },
    };
  } catch (error) {
    controller.abort();
    throw error;
  }
}

// The library and compiled module can be shared. Each invocation gets a new Python heap,
// filesystem and simulator callback. None of these objects is visible to a problem's frame.
function invoke(module, run) {
  const exit = {};
  const check = () => {
    if (run.expired()) throw exit;
  };
  const wasi = {};
  let instance;
  for (const { name, module: source } of WebAssembly.Module.imports(module)) {
    if (source !== "wasi_snapshot_preview1") continue;
    wasi[name] = (...args) => {
      if (name === "proc_exit") throw exit;
      check();
      // A memory.grow invalidates previous views, even during interpreter startup.
      const bytes = new Uint8Array(instance.exports.memory.buffer);
      return run.wasi(bytes, name, BigUint64Array.from(args, BigInt));
    };
  }
  try {
    instance = new WebAssembly.Instance(module, { host: { check }, wasi_snapshot_preview1: wasi });
    instance.exports._start();
  } catch (error) {
    if (error !== exit) return run.finish(String(error));
  }
  return run.finish();
}

// Concurrent invocations share one download. A failed transfer can be retried.
let loading;
export function load() {
  loading ??= prepare().catch((error) => {
    loading = undefined;
    throw error;
  });
  return loading;
}
