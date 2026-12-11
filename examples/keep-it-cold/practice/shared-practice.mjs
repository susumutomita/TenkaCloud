import { V86 } from "./libv86.mjs";
import { mountPracticeConsole } from "./console-ui.js";
import { consoleRequest } from "./console-mailbox.mjs";
import { mountPracticeTools } from "./shared-mounts.mjs";
import { practiceProgress } from "./parity.mjs";
import { attachSerialDisplay } from "./serial-display.mjs";

const absolute=name=>new URL(name,import.meta.url).href;
const assets={simulator:"simulator-386.gz","guest-health":"guest-health","guest-seed":"guest-seed","console-op":"console-op-386","starter-controller.py":"starter-controller.py"};
const encoder=new TextEncoder();
const shellFiles={
  fridge:`#!/bin/sh
case "$1" in
  cool|protect-storage|remove-temporary-grant|reopen) exec /tmp/guest-seed "$1";;
  *) printf '%s\\n' 'fridge cool 4 | fridge protect-storage | fridge remove-temporary-grant | fridge reopen';;
esac
`,
  "app.log":"[training] setpoint changed to 70 C.\n[training] measurement not forwarded. Compare app/index.py (start-of-incident copy) with the deployed source in the Lambda console.\n",
  "aws-changes.log":"[training] Check S3 public-access block on the empty training bucket.\n[training] A temporary inline policy remains on the training role.\n",
};
const boot="ip link set lo up; mkdir -p /tmp/fridge/logs /tmp/fridge/bin /tmp/fridge/app; for f in simulator guest-health guest-seed console-op; do cp /mnt/$f /tmp/$f && chmod 700 /tmp/$f || exit; done; cp /mnt/fridge /tmp/fridge/bin/fridge && chmod 700 /tmp/fridge/bin/fridge && cp /mnt/app.log /mnt/aws-changes.log /tmp/fridge/logs/ && cp /mnt/starter-controller.py /tmp/fridge/app/index.py && chmod 444 /tmp/fridge/app/index.py || exit; printf '\\n%s\\n' PRACTICE_ASSETS_COPIED; export PATH=/tmp/fridge/bin:$PATH; GOMAXPROCS=1 GOMEMLIMIT=350MiB /tmp/simulator -listen 127.0.0.1:4566 -token-file /tmp/keep-token >/tmp/sim.log 2>&1 & practice_pid=$!; practice_ready=no; for i in $(seq 1 100); do if ! kill -0 \"$practice_pid\" 2>/dev/null; then printf '\\n%s\\n' PRACTICE_SIM_EXITED; break; fi; if [ -s /tmp/keep-token ] && /tmp/guest-health >/tmp/health.log; then printf '\\n%s\\n' PRACTICE_SIM_RESPONDED; if /tmp/guest-seed; then /tmp/console-op --mailbox & cd /tmp/fridge; practice_ready=yes; printf '\\n%s\\n' PRACTICE_TOOLS_READY; else printf '\\n%s\\n' PRACTICE_SEED_FAILED; fi; break; fi; if [ $((i % 5)) -eq 0 ]; then printf '\\n%s\\n' PRACTICE_SIM_WAIT; fi; sleep 3; done; if [ \"$practice_ready\" = no ]; then printf '\\n%s\\n' PRACTICE_START_FAILED; fi\n";
function marker(vm,suffix,ms,{failed="",progress=()=>undefined}={}) {
  let tail="";
  return new Promise((resolve,reject)=>{
    const done=(cb)=>{clearTimeout(timer);vm.remove_listener("serial0-output-byte",handle);cb();};
    const timer=setTimeout(()=>done(()=>reject(Error("Linux startup timed out"))),ms);
    function handle(byte) {
      tail=(tail+String.fromCharCode(byte)).slice(-180);
      if(tail.endsWith(suffix))done(resolve);
      else if(failed && tail.endsWith(failed))done(()=>reject(Error("Simulator startup failed")));
      else if(tail.endsWith("\nPRACTICE_ASSETS_COPIED\r\n"))progress("演習ファイルの準備が完了","シミュレーターの応答を待っています");
      else if(tail.endsWith("\nPRACTICE_SIM_WAIT\r\n"))progress("シミュレーターの応答を再確認","シミュレーターの応答を待っています");
      else if(tail.endsWith("\nPRACTICE_SIM_RESPONDED\r\n"))progress("シミュレーターの応答を確認","演習データをセットしています");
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
      if(Array.from(sha,b=>b.toString(16).padStart(2,"0")).join("")!=="2308b0c5c134e0bcdd1f1f0abb4b5bea04cb7ef117a27272dd0dbef0730c0914")throw Error("Controller snapshot hash");
    }
    return data;
  }
  const data=new Uint8Array(await new Response(r.body.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
  if(data.length!==64557218)throw Error("Simulator size");
  const sha=new Uint8Array(await crypto.subtle.digest("SHA-256",data));
  if(Array.from(sha,b=>b.toString(16).padStart(2,"0")).join("")!=="6278e23df2db65f4c9279f478346b1639b6ca9ba2e1295a2673e8abfa572056f")throw Error("Simulator hash");
  return data;
}
function runWorker(snapshot) {
  const worker=new Worker(new URL("recovery-worker.mjs",import.meta.url),{type:"module"});
  return new Promise((resolve,reject)=>{
    const finish=(callback)=>{clearTimeout(timer);worker.terminate();callback();};
    const timer=setTimeout(()=>finish(()=>reject(Error("Python timeout"))),20000);
    worker.onmessage=({data})=>finish(()=>data.result?resolve(data.result):reject(Error("Python rejected")));
    worker.onerror=()=>finish(()=>reject(Error("Python unavailable")));
    worker.postMessage(snapshot);
  });
}
export function mountPracticeConsoleNavigation(document,root,mountLambda) {
  let closeConsole;
  const consoleHome=document.createElement("div");
  consoleHome.className="practice-console-home";
  const consoleHomeTitle=document.createElement("h3");
  consoleHomeTitle.textContent="演習コンソールホーム";
  const lambdaLink=document.createElement("button");
  lambdaLink.type="button";
  lambdaLink.className="practice-service-link";
  lambdaLink.textContent="Lambda";
  const backHome=document.createElement("button");
  backHome.type="button";
  backHome.textContent="コンソールホームに戻る";
  backHome.hidden=true;
  const consoleContent=document.createElement("div");
  consoleContent.hidden=true;
  consoleHome.append(consoleHomeTitle,lambdaLink);
  root.append(consoleHome,backHome,consoleContent);
  lambdaLink.addEventListener("click",()=>{
    consoleHome.hidden=true;
    backHome.hidden=false;
    consoleContent.hidden=false;
    if(!closeConsole)closeConsole=mountLambda(consoleContent);
    backHome.focus({preventScroll:true});
  });
  backHome.addEventListener("click",()=>{
    // Keep any submitted mailbox read and unsaved edits alive while Home is visible.
    consoleContent.hidden=true;
    backHome.hidden=true;
    consoleHome.hidden=false;
    lambdaLink.focus({preventScroll:true});
  });
  return ()=>closeConsole?.();
}
export async function startSharedPractice(document,onVerify,onStartupProgress = () => undefined) {
  const mounts=mountPracticeTools(document);
  const css=document.createElement("link");
  css.rel="stylesheet";
  css.href=absolute("console-ui.css");
  document.head.append(css);
  mounts.terminal.placeholder="環境を立ち上げています…";
  const vm=new V86({wasm_path:absolute("v86.wasm"),bios:{url:absolute("seabios.bin")},
    vga_bios:{url:absolute("vgabios.bin")},bzimage:{url:absolute("buildroot-bzimage68.bin"),async:false},
    memory_size:640*1024*1024,filesystem:{},autostart:true,disable_keyboard:true,disable_speaker:true,
    cmdline:"tsc=reliable random.trust_cpu=on noapic nolapic console=ttyS0"});
  const serial=attachSerialDisplay(vm,mounts.terminal);
  try{
    onStartupProgress("ブラウザー内の環境を起動","環境の応答を待っています");
    await marker(vm,"~% ",120000);
    onStartupProgress("ブラウザー内の環境が起動","演習ファイルを読み込んでいます");
    for(const [name,path]of Object.entries(assets)) {
      const r=await fetch(absolute(path),{credentials:"omit"});
      await vm.create_file("/"+name,await bytes(name,r));
      if(name==="simulator")onStartupProgress("シミュレーター本体の読み込みが完了","演習ファイルを準備しています");
    }
    for(const [name,content]of Object.entries(shellFiles))await vm.create_file("/"+name,encoder.encode(content));
    const ready=marker(vm,"\nPRACTICE_TOOLS_READY\r\n",375000,{failed:"\nPRACTICE_START_FAILED\r\n",progress:onStartupProgress});
    // The guest's interactive serial line has a finite length. Store the
    // fixed bootstrap as a guest-local file instead of pasting a long line.
    await vm.create_file("/practice-start.sh",encoder.encode(boot));
    vm.serial0_send(". /mnt/practice-start.sh\n");
    await ready;
    serial.clear();
    mounts.terminal.placeholder="";
  }catch(err){
    serial.stop();
    await vm.destroy();
    css.remove();
    mounts.terminal.remove();
    mounts.consoleRoot.remove();
    throw err;
  }
  const rawRequest=consoleRequest(vm);
  let queue=Promise.resolve();
  const request=(path,options)=>{
    const reply=queue.then(()=>rawRequest(path,options));
    queue=reply.then(()=>undefined,()=>undefined);
    return reply;
  };
  const commandForm=document.createElement("form");
  commandForm.className="practice-shell-form";
  const prompt=document.createElement("span");
  prompt.className="practice-shell-prompt";
  prompt.setAttribute("aria-hidden","true");
  prompt.textContent="~%";
  const commandInput=document.createElement("input");
  commandInput.type="text";
  commandInput.inputMode="text";
  commandInput.enterKeyHint="go";
  commandInput.id="practiceCommand";
  commandInput.setAttribute("aria-label","Linuxコマンド");
  commandInput.placeholder="ls";
  commandInput.autocomplete="off";
  commandInput.autocapitalize="off";
  commandInput.spellcheck=false;
  const commandButton=document.createElement("button");
  commandButton.type="submit";
  commandButton.textContent="実行";
  commandForm.append(prompt,commandInput,commandButton);
  const logButtons=document.createElement("div");
  logButtons.className="practice-log-buttons";
  logButtons.setAttribute("role","group");
  logButtons.setAttribute("aria-label","ログを開く");
  const logActions=[
    ["アプリのログ","cat logs/app.log"],
    ["AWSのログ","cat logs/aws-changes.log"],
  ].map(([label,command])=>{
    const button=document.createElement("button");
    button.type="button";
    button.textContent=label;
    button.addEventListener("click",()=>void runShell(command));
    return button;
  });
  logButtons.append(...logActions);
  const shell=document.createElement("div");
  shell.className="practice-shell";
  mounts.terminal.before(logButtons,shell);
  shell.append(mounts.terminal,commandForm);
  const terminalStatus=document.createElement("p");
  terminalStatus.className="practice-shell-output-label";
  terminalStatus.setAttribute("role","status");
  terminalStatus.hidden=true;
  terminalStatus.id="practiceTerminalStatus";
  commandInput.setAttribute("aria-describedby",terminalStatus.id);
  shell.after(terminalStatus);
  mounts.terminal.addEventListener("click",()=>{
    if(mounts.terminal.selectionStart===mounts.terminal.selectionEnd) {
      commandInput.focus({preventScroll:true});
    }
  });
  // The guest is an isolated Linux VM, not a host command executor. This
  // compact keyboard entry covers the exercise's defensive commands.
  const shellCommands=new Set(["ls","ls -al","ls -la","ls -l","ls app","ls logs","cat app/index.py","cat logs/app.log","cat logs/aws-changes.log",
    "fridge cool 4","fridge protect-storage","fridge remove-temporary-grant","fridge reopen"]);
  let actionPending=false;
  function setActionPending(pending) {
    actionPending=pending;
    commandButton.disabled=pending;
    for(const button of logActions)button.disabled=pending;
    verifyButton.disabled=pending;
  }
  async function runShell(text,clearInput=false) {
    if(actionPending || !shellCommands.has(text))return;
    terminalStatus.hidden=false;
    delete terminalStatus.dataset.invalid;
    commandInput.removeAttribute("aria-invalid");
    terminalStatus.textContent="実行中…";
    setActionPending(true);
    try {
      const done=marker(vm,"\nPRACTICE_COMMAND_DONE\r\n",30000);
      // Only the existing defensive commands reach the isolated guest.
      vm.serial0_send(text+"; printf '\\n%s\\n' PRACTICE_COMMAND_DONE\n");
      await done;
      if(clearInput && commandInput.value.trim()===text)commandInput.value="";
      terminalStatus.hidden=true;
    } catch {
      terminalStatus.textContent="端末の完了を確認できません。出力を確認してください。";
    } finally {
      setActionPending(false);
    }
  }
  commandForm.addEventListener("submit",e=>{
    e.preventDefault();
    const text=commandInput.value.trim();
    if(!shellCommands.has(text)) {
      terminalStatus.hidden=false;
      terminalStatus.dataset.invalid="true";
      terminalStatus.textContent="この演習では実行できないコマンドです。例: ls";
      commandInput.setAttribute("aria-invalid","true");
      return;
    }
    void runShell(text,true);
  });
  commandInput.addEventListener("input",()=>{
    commandInput.removeAttribute("aria-invalid");
    if(terminalStatus.dataset.invalid==="true") {
      delete terminalStatus.dataset.invalid;
      terminalStatus.hidden=true;
    }
  });
  const verifyButton=document.createElement("button");
  verifyButton.id="verifyPractice";
  verifyButton.type="button";
  verifyButton.textContent="本復旧を完了する";
  const status=document.createElement("p");
  status.id="practiceEvidence";
  status.setAttribute("role","status");
  mounts.consoleRoot.after(verifyButton,status);
  const closeConsole=mountPracticeConsoleNavigation(document,mounts.consoleRoot,content=>
    mountPracticeConsole(content,vm,()=>{
      status.textContent="この画面では演習用Lambdaを操作できます。";
    },request));
  verifyButton.addEventListener("click",async()=>{
    if(actionPending)return;
    setActionPending(true);
    status.textContent="復旧を確認中…";
    try {await onVerify();} finally {setActionPending(false);}
  });
  const read=async()=>await(await request("/practice/recovery-snapshot")).json();
  return {
    read,

    async verify(){
      const snapshot=await read();
      const defense=await(await request("/practice/defense-readback")).json();
      const proof=await runWorker(snapshot);
      const current=await read();
      if(proof.revision!==current.RevisionId || snapshot.Setpoint!==current.Setpoint || snapshot.Mode!==current.Mode)throw Error("Revision changed");
      const o=proof.outcome;
      const progress=practiceProgress({
        ...defense,
        deployedRevision:current.RevisionId,
        handler:{revision:proof.revision,telemetryForwarded:o.ok===true,setpointC:o.setpointC,sampleForwarded:o.simulatedSampleC===4,readyForKitchenService:o.readyForKitchenService},
      });
      let message="4℃の計測を受信。営業を再開できます。";
      if(!progress.app)message="厨房に計測が届いていません。設定温度とLambdaを確認してください。";
      else if(!progress.storage)message="S3のパブリックアクセスブロックが未設定です。";
      else if(!progress.permissions)message="一時ポリシーが残っています。";
      else if(!progress.service)message="メンテナンスが解除されていません。";
      return {progress,target:Number(current.Setpoint),sample:o.simulatedSampleC,message};
    },
    async stop(){
      serial.stop();
      closeConsole?.();
      css.remove();
      shell.remove();
      logButtons.remove();
      terminalStatus.remove();
      verifyButton.remove();
      status.remove();
      mounts.terminal.remove();
      mounts.consoleRoot.remove();
      await vm.destroy();
    },
  };
}
