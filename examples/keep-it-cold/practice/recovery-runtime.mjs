import {
  WASI, File, OpenFile, Directory, PreopenDirectory, ConsoleStdout,
} from "./package/dist/index.js";

const decoder = new TextDecoder("utf-8", { fatal:true });
const encoder = new TextEncoder();
const setpoint = "/tc-keep-it-cold-defense-browser/setpoint";
const mode = "/tc-keep-it-cold-defense-browser/operations-mode";

function decode64(s) {
  return Uint8Array.from(atob(s), c=>c.charCodeAt(0));
}
function dirTree(files) {
  const root = new Directory([]);
  for (const [pathname, data] of Object.entries(files)) {
    const parts = pathname.split("/");
    if (parts.some(p=>!p||p==="."||p==="..")) throw new Error("Invalid QA asset path");
    const filename = parts.pop();
    let dir=root;
    for (const part of parts) {
      if (!dir.contents.has(part)) dir.contents.set(part,new Directory([]));
      dir=dir.contents.get(part);
      if (!(dir instanceof Directory)) throw new Error("Invalid QA asset directory");
    }
    dir.contents.set(filename,new File(data,{readonly:true}));
  }
  // Only virtual files are preopened; there is no host filesystem mount.
  return new PreopenDirectory("/", [...root.contents]);
}
const maxSource = 16 * 1024;
const maxOutput = 1024 * 1024;

// Every case runs in one process, like invocations of one warm Lambda. The
// handler's own prints go to its log; only the driver writes marked lines.
const driver = `import io, json, os, sys, types
from importlib import import_module
request = json.loads(sys.stdin.readline())
channel, encode, decode, mark = sys.stdout, json.dumps, json.loads, request["mark"]
values = {}
class Log(io.TextIOBase):
    text = ""
    def writable(self):
        return True
    def write(self, value):
        self.text = (self.text + value)[-4096:]
        return len(value)
def send(message):
    channel.write(mark + message + "\\n")
    channel.flush()
def failure(kind, message):
    return {"error": {"type": kind[:200], "message": message[:500]}}
def describe(error):
    if isinstance(error, SystemExit):
        return failure("Runtime.ExitError", "The handler called sys.exit().")
    return failure(type(error).__name__, str(error))
def call(request):
    if set(request) != {"service", "operation", "parameters"} or request["service"] != "ssm" or request["operation"] != "GetParameter":
        raise ValueError("Unsupported read-only snapshot operation")
    parameters = request["parameters"]
    if set(parameters) != {"Name"} or parameters["Name"] not in values:
        raise ValueError("Unknown snapshot value")
    return {"result": {"Parameter": {"Name": parameters["Name"], "Value": values[parameters["Name"]]}}}
bridge = types.ModuleType("_simulator_bridge")
bridge.call = call
sys.modules["_simulator_bridge"] = bridge
sys.path.insert(0, "/var/task")
sys.path.insert(1, "/simulator/modules")
os.environ["SETPOINT_PARAMETER"] = "/tc-keep-it-cold-defense-browser/setpoint"
os.environ["MODE_PARAMETER"] = "/tc-keep-it-cold-defense-browser/operations-mode"
handler = broken = None
def invoke(event):
    if broken:
        return broken
    try:
        outcome = handler(event, None)
    except BaseException as error:
        return describe(error)
    try:
        text = encode(outcome, allow_nan=False)
    except Exception as error:
        return failure("Runtime.MarshalError", str(error))
    if len(text) > 8192:
        return failure("Function.ResponseSizeTooLarge", "The response is larger than 8 KiB.")
    return {"outcome": decode(text)}
send("ready")
sys.stdout = sys.stderr = log = Log()
try:
    values.update(request["cases"][0]["values"])
    handler = import_module("index").handler
except BaseException as error:
    broken = describe(error)
for case in request["cases"]:
    values.clear()
    values.update(case["values"])
    result = invoke(case["event"])
    result["log"] = log.text
    log.text = ""
    send(encode(result, separators=(",", ":")))`;

const failed = (type, message) => ({ error: { type, message }, log: "" });

function validSnapshot(snapshot) {
  return snapshot && typeof snapshot.Source === "string" && encoder.encode(snapshot.Source).length <= maxSource &&
    typeof snapshot.RevisionId === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(snapshot.RevisionId);
}

function caseInput(snapshot, { event, Setpoint = snapshot.Setpoint, Mode = snapshot.Mode }) {
  if (!["4", "70"].includes(Setpoint) || !["maintenance", "kitchen-service"].includes(Mode)) {
    throw new Error("Invalid snapshot");
  }
  return { event, values: { [setpoint]: Setpoint, [mode]: Mode } };
}

// Collect the driver's lines. Anything else on the real descriptors comes from
// the handler: it is never read as a result, only counted against the limit.
function resultReader(mark, onStart) {
  const results = [];
  const text = new TextDecoder();
  let started = false, overflow = false, size = 0, line = "";
  const count = (bytes) => {
    size += bytes.length;
    if (size <= maxOutput) return;
    overflow = true;
    throw new Error("Practice output limit");
  };
  return {
    results,
    get started() { return started; },
    get overflow() { return overflow; },
    err: count,
    out(bytes) {
      count(bytes);
      const lines = (line + text.decode(bytes, { stream: true })).split("\n");
      line = lines.pop();
      for (const entry of lines) {
        if (!entry.startsWith(mark)) continue;
        const message = entry.slice(mark.length);
        if (started) results.push(JSON.parse(message));
        else if (message === "ready") { started = true; onStart(); }
      }
    },
  };
}

/**
 * Run saved source against a list of {event, Setpoint?, Mode?} cases.
 * A handler that fails gives an `error` result, which is a fact about the code.
 * An exception from this function means that no verdict was possible.
 */
export async function runRecovery(snapshot, load, cases, onStart = () => undefined) {
  if (!validSnapshot(snapshot) || !Array.isArray(cases) || cases.length < 1) throw new Error("Invalid snapshot");
  const mark = `@${crypto.randomUUID()} `;
  const input = encoder.encode(JSON.stringify({ mark, cases: cases.map((item) => caseInput(snapshot, item)) }) + "\n");
  const [wasm, raw]=await Promise.all([load("python.wasm.gz"),load("python-files.json.gz")]);
  const files=Object.fromEntries(Object.entries(JSON.parse(decoder.decode(raw))).map(([p,data])=>[p,decode64(data)]));
  files["var/task/index.py"]=encoder.encode(snapshot.Source);
  const reader = resultReader(mark, onStart);
  const wasi=new WASI(["python","-I","-B","-c",driver],[],[
    new OpenFile(new File(input,{readonly:true})),
    new ConsoleStdout(reader.out),
    new ConsoleStdout(reader.err),
    dirTree(files),
  ]);
  const module=await WebAssembly.compile(wasm);
  const instance=await WebAssembly.instantiate(module,{wasi_snapshot_preview1:wasi.wasiImport});
  let ended;
  try {
    ended = `exit status ${wasi.start(instance)}`;
  } catch (error) {
    if (!reader.started) throw error;
    ended = String(error?.message ?? error).slice(0, 200);
  }
  if (!reader.started) throw new Error("Practice Python did not start");
  // The process belongs to the handler once it has started. Cases without an
  // answer failed because the code ended or flooded it.
  const missing = reader.overflow
    ? failed("Runtime.OutputLimitExceeded", "The function wrote too much output.")
    : failed("Runtime.ExitError", `The function process ended early (${ended}).`);
  return { revision: snapshot.RevisionId, results: cases.map((_, index) => reader.results[index] ?? missing) };
}
