import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { gunzipSync } from "node:zlib";

const pack=resolve(process.argv[2]);
const loadModule=(name)=>import(pathToFileURL(join(pack,name)));
const {V86}=await loadModule("libv86.mjs");
const {consoleRequest,withPracticeInvocation}=await loadModule("console-mailbox.mjs");
const {assessRecoveryHandler,practiceVerdict}=await loadModule("parity.mjs");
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
  assert.match(await shell("cat app/index.py"),/query = None/);
  const request=consoleRequest(vm);
  const read=async(path)=>(await request(path)).json();
  const group="/tenkacloud/keep-it-cold";
  const cw=async(action,data)=>(await request("/",{method:"POST",headers:{
    "X-Simulator-Service":"logs","X-Simulator-Region":"ap-northeast-1",
    "X-Amz-Target":"Logs_20140328."+action,"Content-Type":"application/x-amz-json-1.1",
  },body:JSON.stringify(data)})).json();
  const groups=await cw("DescribeLogGroups",{limit:50});
  assert.deepEqual(groups.logGroups.map(g=>g.logGroupName),[group]);
  const streams=await cw("DescribeLogStreams",{logGroupName:group,limit:50});
  assert.deepEqual(streams.logStreams.map(s=>s.logStreamName),["app.log","aws-changes.log","cloudtrail-events.log"]);
  const logs=async(name)=>{
    const {events}=await cw("GetLogEvents",{logGroupName:group,logStreamName:name,startFromHead:false,limit:100});
    assert.ok(events.every(e=>Number.isFinite(e.timestamp)&&Number.isFinite(e.ingestionTime)));
    const lines=events.map(e=>e.message);
    const terminal=(await shell("cat logs/"+name)).replaceAll("\r","");
    for (const line of lines) assert.ok(terminal.includes(line),line);
    return lines;
  };
  const app=await logs("app.log");
  assert.ok(app.some(line=>line.includes("70 C.")));
  assert.ok(!app.some(line=>line.includes("4 C.")));
  const before=(await logs("aws-changes.log")).length;
  assert.equal(before,4);
  console.log("PASS: scoped CloudWatch Logs group, streams and starting events match terminal files");
  const history=async()=>(await request("/",{method:"POST",headers:{
    "X-Simulator-Service":"cloudtrail","X-Simulator-Region":"ap-northeast-1",
    "X-Amz-Target":"com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents","Content-Type":"application/x-amz-json-1.1",
  },body:"{}"})).json();
  const recorded=(await history()).Events;
  assert.deepEqual(recorded.map(e=>[e.EventName,e.Username]),[
    ["PutParameter","tc-keep-it-cold-operations"],["PutParameter","tc-keep-it-cold-operations"],
    ["UpdateFunctionCode20150331v2","tc-keep-it-cold-operations"],
    ["PutBucketPublicAccessBlock","kitchen-release"],["UpdateFunctionCode20150331v2","kitchen-release"],
  ]);
  assert.deepEqual((await logs("cloudtrail-events.log")).toReversed(),recorded.map(e=>e.CloudTrailEvent));
  console.log("PASS: the event history, its CloudWatch stream and the terminal file hold the same five starting records");
  const path="/_simulator/v1/lambda/keep-it-cold-controller/source";
  const source=await read(path);
  assert.equal(source.Source,starter.toString());
  const initial=await read("/practice/recovery-snapshot");
  assert.equal(initial.Setpoint,"70");
  assert.deepEqual(await read("/practice/device-setpoint"), {Setpoint:"70"});
  await shell("fridge cool 4");
  assert.deepEqual(await read("/practice/device-setpoint"), {Setpoint:"4"});
  assert.equal((await read("/practice/recovery-snapshot")).Setpoint,"4");
  const cooled=await logs("app.log");
  assert.equal(cooled.length,app.length+1);
  assert.match(cooled.at(-1),/4 C\./);
  console.log("PASS: live SSM setpoint 4 C appeared via CloudWatch GetLogEvents");
  const search = {operation:"search-inventory", name:"Chef's special"};
  const run=(snapshot,cases)=>runRecovery(snapshot,gunzip,cases);
  const grade=async()=>{
    const snapshot=await read("/practice/recovery-snapshot");
    return assessRecoveryHandler(snapshot,run);
  };
  const locked = await run(await read("/practice/recovery-snapshot"), [{event:search}]);
  assert.equal(locked.results[0].outcome.status,"inventory-query-disabled");
  const closed=await grade();
  assert.equal(closed.telemetryForwarded,true);
  assert.equal(closed.inventorySearch,false);
  const save=async(Source,revision)=>{
    const RevisionId=revision??(await read(path)).RevisionId;
    const result=await (await request(path,{method:"PUT",body:JSON.stringify({Source,RevisionId})})).json();
    assert.notEqual(result.RevisionId,RevisionId);
    assert.equal((await read(path)).RevisionId,result.RevisionId);
    return result.RevisionId;
  };
  // Saving code is separate from judging it. Each of these deploys and reads
  // back at its own revision, and only the behavior decides the grade.
  await save("def handler(:\n");
  assert.equal((await run(await read("/practice/recovery-snapshot"),[{event:search}])).results[0].error.type,"SyntaxError");
  assert.equal((await grade()).telemetryForwarded,false);
  await save('def handler(event, context):\n    print("Recovery verified")\n    return {"ok": True, "setpointC": 4, "simulatedSampleC": 4, "readyForKitchenService": True, "item": {"name": "Chef\'s special", "quantity": 3}}\n');
  const pretend=await grade();
  assert.equal(pretend.telemetryForwarded,false);
  assert.equal(pretend.inventorySearch,false);
  await save("import os\ndef handler(event, context):\n    while True:\n        os.write(1, b'x' * 65536)\n");
  assert.equal((await run(await read("/practice/recovery-snapshot"),[{event:search}])).results[0].error.type,"Runtime.OutputLimitExceeded");
  const unusual=`import os
import boto3

STOCK = {"大間のマグロ": 12, "Chef's special": 3, "アイスクリーム": 8}


def refuse(reason):
    print("refused:", reason)
    return {"ok": False, "status": reason}


def setting(name):
    return boto3.client("ssm").get_parameter(Name=os.environ[name])["Parameter"]["Value"]


def handler(event, context):
    operation = event.get("operation")
    if operation == "search-inventory":
        name = event.get("name")
        if not isinstance(name, str) or not 0 < len(name) <= 80:
            return refuse("name")
        return {"ok": True, "item": {"name": name, "quantity": STOCK[name]} if name in STOCK else None}
    sample = event.get("sampleC")
    if operation != "read-temperature" or type(sample) is not int or sample not in range(9):
        return refuse("input")
    if setting("SETPOINT_PARAMETER") != "4":
        return refuse("setpoint")
    return {"ok": True, "setpointC": 4, "simulatedSampleC": sample,
            "readyForKitchenService": setting("MODE_PARAMETER") == "kitchen-service"}
`;
  await save(unusual);
  const different=await grade();
  assert.equal(different.telemetryForwarded,true);
  assert.equal(different.inventorySearch,true);
  assert.equal(different.sampleForwarded,true);
  assert.equal(different.readyForKitchenService,false);
  await assert.rejects(save("# stale",source.RevisionId),/デプロイされませんでした。.*新しいリビジョン/);
  assert.equal((await read(path)).Source,unusual);
  const restored=await save(source.Source);
  console.log("PASS: any source deploys at its own revision; broken, pretending and flooding code fail the grade, another safe version passes, and a stale revision is refused");
  const repaired=source.Source.replace("    # query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))","    query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))");
  assert.notEqual(repaired,source.Source);
  await request(path,{method:"PUT",body:JSON.stringify({
    Source:repaired.trimEnd().replaceAll("\n","\r\n"),RevisionId:restored,
  })});
  const fresh=await read("/practice/recovery-snapshot");
  assert.notEqual(fresh.RevisionId,initial.RevisionId);
  assert.equal(fresh.Source,repaired);
  console.log("PASS: editor text with CRLF and no final newline deployed and read back from the real guest");
  const invoke=withPracticeInvocation(request,run,"keep-it-cold-controller");
  const testEvent=async(event)=>await invoke("/2015-03-31/functions/keep-it-cold-controller/invocations",{
    method:"POST",headers:{"X-Simulator-Service":"lambda","X-Simulator-Region":"ap-northeast-1","Content-Type":"application/json"},
    body:JSON.stringify(event),
  });
  const validSample=await testEvent({operation:"read-temperature",sampleC:6});
  assert.equal(validSample.status,200);
  assert.equal(validSample.headers.has("X-Amz-Function-Error"),false);
  assert.equal((await validSample.json()).simulatedSampleC,6);
  const knownItem=await testEvent(search);
  assert.equal(knownItem.headers.has("X-Amz-Function-Error"),false);
  assert.deepEqual(await knownItem.json(),{ok:true,item:{name:"Chef's special",quantity:3}});
  const missingItem=await testEvent({operation:"search-inventory",name:"Not in stock"});
  assert.deepEqual(await missingItem.json(),{ok:true,item:null});
  const noSample=await testEvent({operation:"read-temperature"});
  assert.equal(noSample.headers.has("X-Amz-Function-Error"),false);
  const rejected=await noSample.json();
  assert.equal(rejected.ok,false);
  assert.equal(rejected.status,"invalid-sample");
  assert.equal(Object.hasOwn(rejected,"simulatedSampleC"),false);
  assert.equal((await read("/practice/recovery-snapshot")).RevisionId,fresh.RevisionId);
  assert.deepEqual(await logs("app.log"),cooled);
  console.log("PASS: scoped Test tab runs the saved revision without changing exercise state");
  const first=await read("/practice/defense-readback");
  assert.equal(first.permissions.incidentKeyInactive,false);
  assert.equal(first.storage.publicAccessBlocked,false);
  const bucket = "tc-keep-it-cold-defense-browser-retained";
  const s3 = `/${bucket}?publicAccessBlock`;
  const flags = ["BlockPublicAcls", "IgnorePublicAcls", "BlockPublicPolicy", "RestrictPublicBuckets"];
  assert.deepEqual(await read("/practice/s3/buckets"), [bucket]);
  assert.deepEqual(await read(`/${bucket}?list-type=2`), {count:1,names:["incident-report.txt"]});
  assert.match(await (await request(s3)).text(), /<BlockPublicAcls>false<\/BlockPublicAcls>/);
  async function saveBlock(values) {
    const body = `<PublicAccessBlockConfiguration>${flags.map((flag,i)=>`<${flag}>${values[i]}</${flag}>`).join("")}</PublicAccessBlockConfiguration>`;
    await request(s3, {method:"PUT",headers:{"Content-Type":"application/xml"},body});
    const readback = await (await request(s3)).text();
    for (const [i, flag] of flags.entries()) assert.ok(readback.includes(`<${flag}>${values[i]}</${flag}>`));
  }
  await saveBlock([true, true, true, false]);
  assert.equal((await read("/practice/defense-readback")).storage.publicAccessBlocked,false);
  await saveBlock([true, true, true, true]);
  assert.equal((await read("/practice/defense-readback")).storage.publicAccessBlocked,true);
  console.log("PASS: console-style S3 ListBuckets, ListObjectsV2, and mixed/full block saves; recovery reads the same native state");
  assert.equal((await read("/practice/defense-readback")).permissions.incidentKeyInactive,false);
  const report=await read(`/${bucket}/incident-report.txt`);
  const owner=/^IAM user: ([A-Za-z0-9-]+)$/m.exec(report)?.[1];
  const key=/^Access key ID: (SIMK[A-F0-9]{16})$/m.exec(report)?.[1];
  assert.ok(owner && key);
  const iam=async(Action,fields)=>(await request("/",{method:"POST",headers:{
    "X-Simulator-Service":"iam","Content-Type":"application/x-www-form-urlencoded",
  },body:new URLSearchParams({Action,Version:"2010-05-08",...fields})})).text();
  assert.match(await iam("ListUsers",{}), new RegExp(`<UserName>${owner}</UserName>`));
  const keys=Array.from((await iam("ListAccessKeys",{UserName:owner})).matchAll(/<AccessKeyId>(SIMK[A-F0-9]{16})<\/AccessKeyId>/g),m=>m[1]);
  assert.equal(keys.length,2);
  assert.ok(keys.includes(key));
  await iam("UpdateAccessKey",{UserName:owner,AccessKeyId:keys.find((id)=>id!==key),Status:"Inactive"});
  assert.equal((await read("/practice/defense-readback")).permissions.incidentKeyInactive,false);
  await iam("UpdateAccessKey",{UserName:owner,AccessKeyId:key,Status:"Inactive"});
  assert.equal((await read("/practice/defense-readback")).permissions.incidentKeyInactive,true);
  console.log("PASS: S3 evidence matches the IAM key; closing S3 or deactivating a different key does not pass");
  await shell("fridge reopen");
  const changes=await logs("aws-changes.log");
  assert.deepEqual(changes.slice(before).map(line=>line.split(" ")[0]),[...Array(6).fill("[Lambda]"),"[S3]","[S3]","[IAM]","[IAM]","[SSM]"]);
  console.log("PASS: CloudWatch Logs and terminal share Lambda save, S3/IAM changes and reopen events");
  const mine=(await history()).Events.filter(e=>e.Username==="practice-session").toReversed();
  assert.deepEqual(mine.map(e=>e.EventName),["PutParameter",...Array(6).fill("UpdateFunctionCode20150331v2"),
    "PutBucketPublicAccessBlock","PutBucketPublicAccessBlock","UpdateAccessKey","UpdateAccessKey","PutParameter"]);
  assert.equal(JSON.parse(mine.at(-2).CloudTrailEvent).requestParameters.accessKeyId,key);
  const copy=await read("/practice/evidence-snapshot");
  assert.equal(copy.reportedKeyId,key);
  assert.deepEqual([copy.setpoint,copy.mode],["4","kitchen-service"]);
  assert.ok(Object.values(copy.publicAccessBlock).every(Boolean));
  assert.ok(copy.accessKeys.length===2 && copy.accessKeys.every(({status})=>status==="Inactive"));
  assert.equal(copy.trail.Events.length,recorded.length+mine.length);
  assert.equal(copy.changes.events.length,changes.length);
  assert.ok(copy.app.events.some(({message})=>message.includes("setpoint changed to 70 C.")));
  assert.equal(copy.revision,(await read("/practice/recovery-snapshot")).RevisionId);
  console.log("PASS: the event history gained only the player's own changes, and the evidence copy matches the live state");
  const final=await read("/practice/recovery-snapshot");
  const defense=await read("/practice/defense-readback");
  const {progress}=practiceVerdict({current:final,proof:await assessRecoveryHandler(final,run),defense});
  assert.deepEqual(progress,{app:true,storage:true,permissions:true,kitchen:true,service:true});
  console.log("PASS: guest Linux, app/log files, real Simulator SSM, Lambda revision, S3, IAM and recovery telemetry");
} catch(err) {
  console.error(err, "\nGuest tail:\n"+serial.slice(-2200));
  process.exitCode=1;
} finally { await vm.destroy(); }
