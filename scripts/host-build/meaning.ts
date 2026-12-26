import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { build } from "esbuild";
import { writeLicenses } from "./licenses";

/** Where `rust/crates/console/src/purpose/meaning.rs` looks for the worker. */
const PLACE = "assets/meaning";

/** Adds to the organizers' page what finds problems by their meaning, in the browser. */
export async function buildMeaning(repositoryRoot: string, output: string): Promise<void> {
  const { metafile } = await build({
    absWorkingDir: repositoryRoot,
    entryPoints: ["rust/crates/console/js/meaning.js"],
    outfile: join(output, PLACE, "worker.js"),
    bundle: true,
    format: "esm",
    minify: true,
    target: "es2023",
    legalComments: "none",
    logLevel: "warning",
    metafile: true,
  });
  writeLicenses(repositoryRoot, output, metafile);
  // The library is built for exactly this version of the program that runs the model.
  const library = createRequire(join(repositoryRoot, "package.json"));
  const { resolve } = createRequire(library.resolve("@huggingface/transformers"));
  const program = readFileSync(resolve("onnxruntime-web/ort-wasm-simd-threaded.asyncify.wasm"));
  mkdirSync(join(output, PLACE), { recursive: true });
  // Cloudflare serves no file of more than 25 MiB, and this one shrinks to a quarter.
  writeFileSync(join(output, PLACE, "onnxruntime.wasm.gz"), gzipSync(program, { level: 9 }));
}
