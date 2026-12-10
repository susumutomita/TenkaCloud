import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { gunzipSync } from "node:zlib";

const pack=resolve(process.argv[2]);
const loadModule=(name)=>import(pathToFileURL(join(pack,name)));
const {V86}=await loadModule("libv86.mjs");
const {consoleRequest}=await loadModule("console-mailbox.mjs");
const {practiceProgress}=await loadModule("parity.mjs");
const {runRecovery}=await loadModule("recovery-runtime.mjs");
const local=(name)=>readFile(join(pack,name));
const bytes=(buf)=>new Uint8Array(buf);
const gunzip=async(name)=>Uint8Array.from(gunzipSync(await local(name))).buffer;
const vm=new V86({
  wasm_path:join(pack,"v86.wasm"),bios:{url:join(pack,"seabios.bin")},
  vga_bios:{url:join(pack,"vgabios.bin")},bzimage:{url:resolve(process.argv[3]||join(pack,"buildroot-bzimage68.bin")),async:false},
  memory_size:640*1024*1024,filesystem:{},autostart:true,disable_keyboard:true,disable_speaker:true,
  cmdline:"tsc=reliable random.trust_cpu=on noapic nolapic console=ttyS0",
});
let serial="";
let pending;
vm.add_listener("serial0-output-byte",byte=>{
  serial+=String.fromCharCode(byte);
  if(pending && serial.endsWith(pending.match))pending.done();
});
function wait(match,ms=50_000){
  assert.equal(pending,undefined);
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>{pending=undefined;reject(new Error("Missing guest output: "+match));},ms);
    pending={match,done(){clearTimeout(timer);pending=undefined;resolve();}};
  });
}
let commandIndex=0;
async function shell(cmd){
  const offset=serial.length;
  const token="PRACTICE_NODE_COMMAND_"+(++commandIndex);
  const marker=wait("\n"+token+"\r\n");
  vm.serial0_send(cmd+" && printf '\\n%s\\n' "+token+"\n");
  await marker;
  return serial.slice(offset);
}
try {
  await wait("~% ",100_000);
  console.log("Guest Linux shell ready");
  const starter=await local("starter-controller.py");
  const shellSource="#!/bin/sh\nexec /tmp/guest-seed \"$1\"\n";
  for(const [name,data] of Object.entries({
    simulator: bytes(gunzipSync(await local("simulator-386.gz"))),
    "guest-health":bytes(await local("guest-health")),
    "guest-seed":bytes(await local("guest-seed")),
    "console-op":bytes(await local("console-op-386")),
    "starter-controller.py":bytes(starter),
    "fridge":bytes(Buffer.from(shellSource)),
    "app.log":bytes(Buffer.from("Defensive measurement recovery exercise.\n")),
    "aws-changes.log":bytes(Buffer.from("Check isolated S3 and IAM settings.\n")),
  })) await vm.create_file("/"+name,data);
  const front=await local("shared-practice.mjs");
  const boot=JSON.parse(/^const boot=(".*");$/m.exec(front.toString())[1]);
  const ready=wait("\nPRACTICE_BOOT_DIAGNOSTIC_DONE\r\n",195_000);
  await vm.create_file("/practice-start.sh",bytes(Buffer.from(boot)));
  vm.serial0_send(". /mnt/practice-start.sh; printf '\\n%s\\n' PRACTICE_BOOT_DIAGNOSTIC_DONE\n");
  await ready;
  if (!serial.includes("\nPRACTICE_TOOLS_READY\r\n")) {
    const details=await shell("tail -30 /tmp/sim.log; cat /tmp/health.log");
    throw new Error("Simulator startup did not finish: "+details);
  }
  console.log("Native simulator responding");

  assert.match((await shell("ls")).replace(/\x1b\[[0-9;]*m/g,""),/app\s+bin\s+logs/);
  assert.match(await shell("cat app/index.py"),/forwarded_c = None/);
  const request=consoleRequest(vm);
  const read=async(path)=>(await request(path)).json();
  const path="/_simulator/v1/lambda/keep-it-cold-controller/source";
  const source=await read(path);
  assert.equal(source.Source,starter.toString());
  const initial=await read("/practice/recovery-snapshot");
  assert.equal(initial.Setpoint,"70");
  await shell("fridge cool 4");
  assert.equal((await read("/practice/recovery-snapshot")).Setpoint,"4");
  await request(path,{method:"PUT",body:JSON.stringify({
    Source:source.Source.replace("    forwarded_c = None","    forwarded_c = sample_c"),RevisionId:source.RevisionId,
  })});
  const fresh=await read("/practice/recovery-snapshot");
  assert.notEqual(fresh.RevisionId,initial.RevisionId);
  const first=await read("/practice/defense-readback");
  assert.equal(first.permissions.emergencyGrantActive,true);
  assert.equal(first.storage.publicAccessBlocked,false);
  await shell("fridge protect-storage");
  await shell("fridge remove-temporary-grant");
  await shell("fridge reopen");
  const final=await read("/practice/recovery-snapshot");
  const defense=await read("/practice/defense-readback");
  const proof=await runRecovery(final,gunzip);
  assert.equal(practiceProgress({
    ...defense,deployedRevision:final.RevisionId,
    handler:{revision:proof.revision,telemetryForwarded:proof.outcome.ok,
      setpointC:proof.outcome.setpointC,sampleForwarded:proof.outcome.simulatedSampleC===4,
      readyForKitchenService:proof.outcome.readyForKitchenService},
  }).service,true);
  console.log("PASS: guest Linux, app/log files, real Simulator SSM, Lambda revision, S3, IAM and recovery telemetry");
} catch(err) {
  console.error(err, "\nGuest tail:\n"+serial.slice(-2200));
  process.exitCode=1;
} finally { await vm.destroy(); }
