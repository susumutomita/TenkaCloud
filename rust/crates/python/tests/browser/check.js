// A real worker so the host and CPython use the same WebAssembly engine.
import { load } from "./python/run.js";

function equal(actual, expected) {
  if (JSON.stringify(actual) !== JSON.stringify(expected))
    throw new Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}

async function check() {
  const [runtime, again] = await Promise.all([load(), load()]);
  if (runtime !== again) throw new Error("The page loaded Python twice.");
  const code = new Uint8Array(await (await fetch("./guest.zip")).arrayBuffer());
  const asked = [];
  const ask = (line) => {
    const { service, operation, input } = JSON.parse(line);
    equal([service, operation], ["ssm", "GetParameter"]);
    const { Name } = JSON.parse(input);
    asked.push(Name);
    return JSON.stringify({ status: 200, output: { Parameter: { Value: Name } } });
  };
  const call = (event, team = "red") => {
    const body = new TextEncoder().encode(JSON.stringify(event));
    const settings = ["guest.handler", [["TEAM", team]], { function_name: "demo" }, 1];
    const raw = runtime.call(code, body, JSON.stringify(settings), ask);
    const { failed, log, payload } = JSON.parse(raw);
    const result = JSON.parse(payload);
    if (failed) return result.errorType;
    if (event !== "ask") equal(new TextDecoder().decode(new Uint8Array(log)), "hello\n");
    return result;
  };
  equal(call("天下"), ["天下", "red", "demo", 1]);
  equal(call("ask"), ["/a", "/b"]);
  equal(asked, ["/a", "/b"]);
  equal(call("read"), "FileNotFoundError");
  equal(call("grow"), "MemoryError");
  equal(call("spin"), "Sandbox.Timedout");
  equal(call("next", "blue"), ["next", "blue", "demo", 1]);
}

check().then(
  () => self.postMessage({ done: true }),
  (error) => self.postMessage({ error: String(error) }),
);
