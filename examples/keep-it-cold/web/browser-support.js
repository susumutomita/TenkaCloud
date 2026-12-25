// The 64-bit edition runs its Linux kernel in WebAssembly, which needs JSPI. Without
// it, the kernel refuses to start only after more than 100 MB has been downloaded.
export function runsPractice(entry, wasm = globalThis.WebAssembly) {
  if (entry !== "arm64-practice.mjs") return true;
  return typeof wasm?.Suspending === "function" && typeof wasm.promising === "function";
}
