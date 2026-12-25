// Turns texts into numbers that are close to each other when the texts mean similar things.
//
// It runs apart from the page, so that the page stays quick. `crates/console/src/meaning.rs`
// starts it and compares the numbers. Nothing that is sent here leaves the browser: only the
// language model comes from another site.
import { AutoConfig, AutoModel, AutoTokenizer, env } from "@huggingface/transformers";

/** Longer texts do not fit into what a graphics card may be asked for at once. */
const MOST_TOKENS = 2700;

const { wasm } = env.backends.onnx;
env.allowLocalModels = false;
env.useWasmCache = false;
// Without this, the program that runs the model would come from another site.
wasm.wasmPaths = undefined;
wasm.numThreads = 1;

let tokenizer;
let model;

async function program() {
  const packed = await fetch(new URL("onnxruntime.wasm.gz", import.meta.url));
  if (!packed.ok) throw new Error(`onnxruntime.wasm.gz: ${packed.status}`);
  return new Response(packed.body.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer();
}

async function load({ model: name, revision }) {
  const progress_callback = ({ progress }) => {
    if (progress) self.postMessage({ progress });
  };
  wasm.wasmBinary = await program();
  const options = { revision, progress_callback };
  const config = await AutoConfig.from_pretrained(name, options);
  // Only texts are compared here, so the parts for pictures and sounds are not fetched.
  Object.assign(config, { vision_config: null, audio_config: null });
  tokenizer = await AutoTokenizer.from_pretrained(name, options);
  const how = { ...options, config, device: "webgpu", dtype: "q4" };
  model = await AutoModel.from_pretrained(name, how);
}

async function embed(text) {
  const words = await tokenizer(text, { truncation: false });
  const count = words.input_ids.dims.at(-1);
  if (count > MOST_TOKENS) throw new Error(`The text is too long: ${count} > ${MOST_TOKENS}`);
  const { sentence_embedding: meaning } = await model(words);
  return Float32Array.from(meaning.data);
}

self.onmessage = async ({ data }) => {
  try {
    const done = data.text === undefined ? await load(data) : await embed(data.text);
    self.postMessage({ done });
  } catch (error) {
    self.postMessage({ error: String(error?.message ?? error) });
  }
};
