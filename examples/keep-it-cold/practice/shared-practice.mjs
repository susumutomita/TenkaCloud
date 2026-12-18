import { V86 } from "./libv86.mjs";
import * as consoleUI from "./console-ui.js";
import { consoleRequest, withPracticeInvocation } from "./console-mailbox.mjs";
import { functionName } from "./console-contract.mjs";
import { mountPracticeTools } from "./shared-mounts.mjs";
import { practiceVerdict, readVerifiedRecovery } from "./parity.mjs";
import { attachSerialDisplay, mountSerialTerminal } from "./serial-display.mjs";

const absolute=name=>new URL(name,import.meta.url).href;
const assets={simulator:"simulator-386.gz","guest-health":"guest-health","guest-seed":"guest-seed","console-op":"console-op-386","starter-controller.py":"starter-controller.py"};
const encoder=new TextEncoder();
const shellFiles={
  fridge:`#!/bin/sh
usage() {
  printf '%s\\n' 'Usage: fridge cool 4 | fridge protect-storage | fridge reopen' >&2
  exit 2
}
case "\${1-}" in
  cool)
    [ "$#" -eq 2 ] && [ "$2" = 4 ] || usage
    exec /tmp/guest-seed cool
    ;;
  protect-storage|reopen)
    [ "$#" -eq 1 ] || usage
    exec /tmp/guest-seed "$1"
    ;;
  *) usage;;
esac
`,
  "app.log":"[training] setpoint changed to 70 C.\n[training] Inventory search disabled after a recorded SQL injection incident. Compare app/index.py with the deployed source in the Lambda console.\n",
  "aws-changes.log":"[training] S3 incident-report.txt identifies the affected IAM key. Check the bucket settings and the matching key status.\n",
};
const boot="ip link set lo up; mkdir -p /tmp/fridge/logs /tmp/fridge/bin /tmp/fridge/app; for f in simulator guest-health guest-seed console-op; do cp /mnt/$f /tmp/$f && chmod 700 /tmp/$f || exit; done; cp /mnt/fridge /tmp/fridge/bin/fridge && chmod 700 /tmp/fridge/bin/fridge && cp /mnt/app.log /mnt/aws-changes.log /tmp/fridge/logs/ && cp /mnt/starter-controller.py /tmp/fridge/app/index.py && chmod 444 /tmp/fridge/app/index.py || exit; printf '\\n%s\\n' PRACTICE_ASSETS_COPIED; export PATH=/tmp/fridge/bin:$PATH TERM=xterm; GOMAXPROCS=1 GOMEMLIMIT=350MiB /tmp/simulator -listen 127.0.0.1:4566 -token-file /tmp/keep-token >/tmp/sim.log 2>&1 & practice_pid=$!; practice_ready=no; for i in $(seq 1 100); do if ! kill -0 \"$practice_pid\" 2>/dev/null; then printf '\\n%s\\n' PRACTICE_SIM_EXITED; break; fi; if [ -s /tmp/keep-token ] && /tmp/guest-health >/tmp/health.log; then printf '\\n%s\\n' PRACTICE_SIM_RESPONDED; if /tmp/guest-seed; then /tmp/console-op --mailbox & cd /tmp/fridge; practice_ready=yes; printf '\\n%s\\n' PRACTICE_TOOLS_READY; else printf '\\n%s\\n' PRACTICE_SEED_FAILED; fi; break; fi; if [ $((i % 5)) -eq 0 ]; then if [ -s /tmp/health.log ]; then tail -n 3 /tmp/health.log; else echo 'guest health: waiting for token file'; fi; printf '\\n%s\\n' PRACTICE_SIM_WAIT; fi; sleep 3; done; if [ \"$practice_ready\" = no ]; then printf '\\n%s\\n' PRACTICE_START_FAILED; fi\n";
function marker(vm,suffix,ms,{failed="",progress=()=>undefined,say=(ja)=>ja}={}) {
  let tail="";
  return new Promise((resolve,reject)=>{
    const done=(cb)=>{clearTimeout(timer);vm.remove_listener("serial0-output-byte",handle);cb();};
    const timer=setTimeout(()=>done(()=>reject(Error("Linux startup timed out"))),ms);
    function handle(byte) {
      tail=(tail+String.fromCharCode(byte)).slice(-180);
      if(tail.endsWith(suffix))done(resolve);
      else if(failed && tail.endsWith(failed))done(()=>reject(Error("Simulator startup failed")));
      else if(tail.endsWith("\nPRACTICE_ASSETS_COPIED\r\n"))progress(say("演習ファイルの準備が完了", "Exercise files are ready"),say("シミュレーターの応答を待っています", "Waiting for the simulator"));
      else if(tail.endsWith("\nPRACTICE_SIM_WAIT\r\n"))progress(say("シミュレーターの応答を再確認", "Checking the simulator again"),say("シミュレーターの応答を待っています", "Waiting for the simulator"));
      else if(tail.endsWith("\nPRACTICE_SIM_RESPONDED\r\n"))progress(say("シミュレーターの応答を確認", "Simulator responded"),say("演習データをセットしています", "Preparing exercise data"));
    }
    vm.add_listener("serial0-output-byte",handle);
  });
}
async function bytes(name,r){
  if(!r.ok || !r.body)throw Error("Practice asset unavailable");
  if(name!=="simulator") {
    const data=new Uint8Array(await r.arrayBuffer());
    if(name==="starter-controller.py") {
      const sha=new Uint8Array(await crypto.subtle.digest("SHA-256",data));
      const known=[
        "2308b0c5c134e0bcdd1f1f0abb4b5bea04cb7ef117a27272dd0dbef0730c0914",
        "1e7bb49adc3d6d8fe2a812e5472cf310575d3b820cbf26c8b5843944ee13543b",
      ];
      if(!known.includes(Array.from(sha,b=>b.toString(16).padStart(2,"0")).join("")))throw Error("Controller snapshot hash");
    }
    return data;
  }
  const data=new Uint8Array(await new Response(r.body.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
  if(data.length!==74805410)throw Error("Simulator size");
  const sha=new Uint8Array(await crypto.subtle.digest("SHA-256",data));
  if(Array.from(sha,b=>b.toString(16).padStart(2,"0")).join("")!=="61fc932fdbbcdad988556d350fb6561d84202a337b281f415066e139c8f8f74c")throw Error("Simulator hash");
  return data;
}
function runWorker(snapshot, event = { operation: "read-temperature", sampleC: 4 }) {
  const worker=new Worker(new URL("recovery-worker.mjs",import.meta.url),{type:"module"});
  return new Promise((resolve,reject)=>{
    const finish=(callback)=>{clearTimeout(timer);worker.terminate();callback();};
    const timer=setTimeout(()=>finish(()=>reject(Error("Python timeout"))),20000);
    worker.onmessage=({data})=>finish(()=>data.result?resolve(data.result):reject(Error("Python rejected")));
    worker.onerror=()=>finish(()=>reject(Error("Python unavailable")));
    worker.postMessage({ snapshot, event });
  });
}
export async function startSharedPractice(document,onVerify,onStartupProgress = () => undefined) {
  const say=(ja,en)=>document.documentElement.lang==="en"?en:ja;
  const mounts=mountPracticeTools(document,say);
  const landing=mounts.terminal.parentElement;
  const startupPane=document.getElementById("practiceStartupSerial");
  startupPane.append(mounts.terminal);
  const css=document.createElement("link");
  css.rel="stylesheet";
  css.href=absolute("console-ui.css");
  document.head.append(css);
  mounts.terminal.placeholder=say("環境を立ち上げています…", "Starting the environment\u2026");
  const vm=new V86({wasm_path:absolute("v86.wasm"),bios:{url:absolute("seabios.bin")},
    vga_bios:{url:absolute("vgabios.bin")},bzimage:{url:absolute("buildroot-bzimage68.bin"),async:false},
    memory_size:640*1024*1024,filesystem:{},autostart:true,disable_keyboard:true,disable_mouse:true,disable_speaker:true,
    cmdline:"tsc=reliable random.trust_cpu=on noapic nolapic console=ttyS0"});
  const startupSerial=attachSerialDisplay(vm,mounts.terminal);
  const rawRequest=consoleRequest(vm,{ say });
  let terminal;
  try{
    onStartupProgress(say("ブラウザー内の環境を起動", "Starting the browser environment"),say("環境の応答を待っています", "Waiting for the environment"));
    await marker(vm,"~% ",120000);
    onStartupProgress(say("ブラウザー内の環境が起動", "Browser environment is ready"),say("演習ファイルを読み込んでいます", "Loading exercise files"));
    for(const [name,path]of Object.entries(assets)) {
      const r=await fetch(absolute(path),{credentials:"omit"});
      await vm.create_file("/"+name,await bytes(name,r));
      if(name==="simulator")onStartupProgress(say("シミュレーター本体の読み込みが完了", "Simulator loaded"),say("演習ファイルを準備しています", "Preparing exercise files"));
    }
    for(const [name,content]of Object.entries(shellFiles))await vm.create_file("/"+name,encoder.encode(content));
    const ready=marker(vm,"\nPRACTICE_TOOLS_READY\r\n",375000,{failed:"\nPRACTICE_START_FAILED\r\n",progress:onStartupProgress,say});
    // The guest's interactive serial line has a finite length. Store the
    // fixed bootstrap as a guest-local file instead of pasting a long line.
    await vm.create_file("/practice-start.sh",encoder.encode(boot));
    vm.serial0_send(". /mnt/practice-start.sh\n");
    await ready;
    onStartupProgress(
      say("コンソールとの接続を確認", "Checking the console connection"),
      say("冷蔵庫から設定温度を読み取っています", "Reading the refrigerator setpoint"),
    );
    const firstReading=await(await rawRequest("/practice/device-setpoint")).json();
    if (firstReading.Setpoint !== "70") throw Error("Invalid initial device reading");
    const [{Terminal},{FitAddon}]=await Promise.all([
      import("./xterm.mjs"),import("./xterm-fit.mjs"),
    ]);
    const terminalCss=document.createElement("link");
    terminalCss.rel="stylesheet";
    terminalCss.href=absolute("xterm.css");
    try {
      await new Promise((resolve,reject)=>{
        terminalCss.onload=resolve;
        terminalCss.onerror=()=>reject(Error("Terminal stylesheet is unavailable"));
        css.after(terminalCss);
      });
      landing.append(mounts.terminal);
      const bootOutput=startupSerial.stop();
      terminal=mountSerialTerminal(document,vm,mounts.terminal,Terminal,FitAddon,say,bootOutput);
    } catch (error) {
      terminalCss.remove();
      throw error;
    }
    terminal.css=terminalCss;
    mounts.terminal.remove();
  }catch(err){
    startupSerial.stop();
    startupPane.append(mounts.terminal);
    await vm.destroy();
    css.remove();
    mounts.consoleRoot.remove();
    throw err;
  }
  let queue=Promise.resolve();
  const request=(path,options)=>{
    const reply=queue.then(()=>rawRequest(path,options));
    queue=reply.then(()=>undefined,()=>undefined);
    return reply;
  };
  const consoleInvoke = withPracticeInvocation(request, runWorker, functionName);
  const verifyButton=document.createElement("button");
  verifyButton.id="verifyPractice";
  verifyButton.type="button";
  verifyButton.className="primary";
  verifyButton.textContent=say("復旧を確認", "Verify recovery");
  const status=document.createElement("p");
  status.id="practiceEvidence";
  status.setAttribute("role","status");
  mounts.recovery.append(verifyButton,status);
  mounts.recovery.hidden=false;
  let closeConsole;
  // Local development may still use the original pinned Lambda-only bundle.
  const mountConsole = consoleUI.mountPracticeConsoleWorkspace ?? consoleUI.mountPracticeConsole;
  verifyButton.addEventListener("click",async()=>{
    verifyButton.disabled=true;
    status.textContent=say("復旧を確認中…", "Checking recovery\u2026");
    try {await onVerify();} finally {verifyButton.disabled=false;}
  });
  const read=async()=>await(await request("/practice/recovery-snapshot")).json();
  return {
    readSetpoint:async()=>await(await request("/practice/device-setpoint")).json(),
    focusTerminal:terminal.focus,
    openConsole(){if(!closeConsole)closeConsole=mountConsole(mounts.consoleRoot,vm,()=>{status.textContent=say("この画面では演習用Lambdaを操作できます。", "This console shows the simulated Lambda and CloudWatch services.");},consoleInvoke);},
    async verify(){
      const observation = await readVerifiedRecovery(
        read, async()=>await(await request("/practice/defense-readback")).json(), runWorker
      );
      const verdict=practiceVerdict(observation);
      const { progress }=verdict;
      let message=say("復旧を確認しました。営業を再開できます。", "Recovery verified. The restaurant can reopen.");
      if (progress.storage===false) message=say("S3のパブリックアクセスブロックを確認してください。", "Check S3 Block Public Access.");
      else if (progress.permissions===false) message=say("調査記録のアクセスキーがIAMで無効になっているか確認してください。", "Check that the access key identified in the incident report is inactive in IAM.");
      else if (progress.app===false && observation.proof?.telemetryForwarded) message=say("在庫検索がまだ復旧していません。Lambdaの在庫検索を確認してください。", "Inventory search is still down. Check the Lambda inventory query.");
      else if (progress.app===false) message=say("厨房に計測が届いていません。設定温度とLambdaを確認してください。", "The kitchen has not received a reading. Check the temperature setting and Lambda.");
      else if (progress.service===null) {
        const status=(value)=>value===null?say("未確認","Not verified"):say("完了","Done");
        message=say(
          `復旧確認：Lambda ${status(progress.app)}、S3 ${status(progress.storage)}、IAM ${status(progress.permissions)}`,
          `Recovery: Lambda ${status(progress.app)}, S3 ${status(progress.storage)}, IAM ${status(progress.permissions)}`,
        );
      }
      else if (!progress.service) message=say("冷却と防御の設定は確認できました。ターミナルで fridge reopen を実行し、復旧を確認してください。", "Cooling and defenses are verified. Run fridge reopen in the terminal, then verify again.");
      return { ...verdict, message };
    },
    async stop(){
      terminal.stop();
      terminal.css.remove();
      closeConsole?.();
      css.remove();
      mounts.recovery.hidden=true;
      verifyButton.remove();
      status.remove();
      mounts.terminal.remove();
      mounts.consoleRoot.remove();
      await vm.destroy();
    },
  };
}
