import {
  WASI, File, OpenFile, Directory, PreopenDirectory, ConsoleStdout,
} from "./package/dist/index.js";

const sourceHashes = new Set([
  "2308b0c5c134e0bcdd1f1f0abb4b5bea04cb7ef117a27272dd0dbef0730c0914",
  "d679d2e9ba87be633a0e25e82a0028737351d6df639e8da3bcdf3a8ab8df1147",
  "4349e236c9204ebda3c2a942deecd239244cc2d4444f9235778ca3667788f426",
  "3670dd95e563e63b7711f1bf268bcb9c6d79a4b05be86987e613c7532b4d433f",
]);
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
const driver = `import json, os, sys, types
from importlib import import_module
request = json.loads(sys.stdin.readline())
values = request["values"]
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
outcome = import_module("index").handler(request["event"], None)
print(json.dumps(outcome, allow_nan=False, separators=(",", ":")), flush=True)`;

export async function runRecovery(snapshot, load, event = { operation: "read-temperature", sampleC: 4 }) {
  if (!snapshot || typeof snapshot.Source !== "string" || snapshot.Source.length>16384 ||
      typeof snapshot.RevisionId!=="string" || !/^[A-Za-z0-9_-]{1,128}$/.test(snapshot.RevisionId) ||
      !["4","70"].includes(snapshot.Setpoint) || !["maintenance","kitchen-service"].includes(snapshot.Mode)) {
    throw new Error("Invalid snapshot");
  }
  const source=encoder.encode(snapshot.Source);
  const digest=new Uint8Array(await crypto.subtle.digest("SHA-256", source));
  const hash=Array.from(digest,b=>b.toString(16).padStart(2,"0")).join("");
  if (!sourceHashes.has(hash)) throw new Error("Unsupported training source");
  const [wasm, raw]=await Promise.all([load("python.wasm.gz"),load("python-files.json.gz")]);
  const files=Object.fromEntries(Object.entries(JSON.parse(decoder.decode(raw))).map(([p,data])=>[p,decode64(data)]));
  files["var/task/index.py"]=source;
  const input=encoder.encode(JSON.stringify({values:{[setpoint]:snapshot.Setpoint,[mode]: snapshot.Mode},event})+"\n");
  const lines=[];
  let size=0;
  const record=(category)=>(line)=>{
    size+=line.length;
    if (size>8192) throw new Error("Practice output limit");
    if (category==="out") lines.push(line);
  };
  const wasi=new WASI(["python","-I","-B","-c",driver],[],[
    new OpenFile(new File(input,{readonly:true})),
    ConsoleStdout.lineBuffered(record("out")),
    ConsoleStdout.lineBuffered(record("err")),
    dirTree(files),
  ]);
  const module=await WebAssembly.compile(wasm);
  const instance=await WebAssembly.instantiate(module,{wasi_snapshot_preview1:wasi.wasiImport});
  if (wasi.start(instance)!==0 || lines.length!==1) throw new Error("Practice Python did not return a valid result");
  return {revision:snapshot.RevisionId, outcome:JSON.parse(lines[0])};
}
