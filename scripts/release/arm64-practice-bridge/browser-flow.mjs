import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {startProxy} from "./https-proxy.mjs";
import {cliState,defenseWrites,sameHistory,shellScript} from "./participant-cli.mjs";
import {verifyRouted} from "./routed-proof.mjs";
import {createHash} from "node:crypto";
import {chromium} from "playwright";
// Recovery-only journey adapted from the exact Jammy qualification's fixed
// browser harness. No exploit attempts, live AWS endpoints, session dumps,
// screenshots, traces, payload traffic logs, or downloads retained.
const [work,tls,exe,anchoredPlan,host] = process.argv.slice(2);
const hostNode = { aarch64: "arm64", x86_64: "x64" };
assert.equal(process.platform, "linux");
assert.ok(Object.hasOwn(hostNode, host));
assert.equal(process.arch, hostNode[host]);
const approved = readFileSync(anchoredPlan);
assert.equal(createHash("sha256").update(approved).digest("hex"),process.env.ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256);
const {expected} = JSON.parse(approved);
const proxy = await startProxy(8789,tls);
const {origin} = proxy;
let browser,phase="launch",page;
const errors=[],outside=[],missing=[];
const log=name=>{phase=name;console.log(new Date().toISOString(),name)};
const hash=s=>createHash("sha256").update(s).digest("hex");
try{
 log("Actual HTTPS Pages Functions response, isolation and sealed bytes");
 await verifyRouted(origin,join(work,"cold"),expected.manifestSha256);
 log("Native Chromium sandbox on Linux " + host);
 browser=await chromium.launch({headless:true,chromiumSandbox:true,executablePath:exe});
 const context=await browser.newContext({locale:"en-US",viewport:{width:1540,height:1050},acceptDownloads:true,serviceWorkers:"block"});
 await context.route("**/*",r=>{
  const u=new URL(r.request().url());
  if(u.origin===origin&&["GET","HEAD"].includes(r.request().method()))return r.continue();
  outside.push(1);return r.abort();
 });
 page=await context.newPage();
 page.setDefaultTimeout(21000);
 page.on("pageerror",()=>errors.push(1));
 page.on("response",r=>{if(r.status()>=400)missing.push(r.status());});
 const frame=page.frameLocator("iframe.practice-console-frame");
 const button=(name,where=frame)=>where.getByRole("button",{name,exact:true});
 const link=(name,where=frame)=>where.getByRole("link",{name,exact:true});
 const tab=name=>frame.getByRole("tab",{name,exact:true});
 const home=()=>frame.getByRole("heading",{name:"Console Home",exact:true}).waitFor();
 const fromHome=async id=>{
  await home();
  await frame.locator('.console-home-service-list a[href="#/'+id+'"]').click();
 };
 const backHome=async()=>{
  await frame.locator('a[href="#/home"]:visible').first().click();await home();
 };
 const opened=async()=>{
  await page.locator("#verifyPractice").waitFor({state:"attached",timeout:300000});
  assert.equal(await page.evaluate(()=>crossOriginIsolated),true);
  assert.equal(await page.locator("body").getAttribute("data-play-mode"),"practice");
 };
 // Each attempt begins with the choice of mode and ends its start with one notice.
 const begin=async()=>{
  await page.locator("#startWithoutHints").click();await opened();
  await page.locator("#ackHackAlert").click();
 };
 const cli=async(script,marker)=>{
  await page.locator("#logsTab").click();
  await page.locator(".practice-tty-screen .xterm-helper-textarea").focus();
  const encoded=Buffer.from(shellScript(script,marker)).toString("base64");
  assert.ok(encoded.length<3600);
  await page.keyboard.type("printf '%s' '"+encoded+"' | base64 -d | /bin/sh");
  await page.keyboard.press("Enter");
  await page.locator(".xterm-rows").getByText(marker,{exact:true}).waitFor({timeout:98000});
 };
 const noClear=async()=>{
  await page.locator("#fridgeTab").click();
  await page.locator("#verifyPractice").click();
  await page.locator("#practiceEvidence").filter({hasText:"Not cleared yet."}).waitFor({timeout:55000});
  assert.equal(await page.locator("#roundResult").evaluate(el=>el.open),false);
 };
 const download=async(control,limit)=>{
  const [file]=await Promise.all([page.waitForEvent("download"),control.click()]);
  try{
   const stream=await file.createReadStream();const chunks=[];let size=0;
   for await(const data of stream){size+=data.length;assert.ok(size<=limit);chunks.push(data);}
   return Buffer.concat(chunks).toString("utf8").replaceAll("\r\n","\n");
  } finally {await file.delete();}
 };
 log("Open normal advanced entry");
 await page.goto(origin+"/keep-it-cold/?lang=en&mode=practice",{waitUntil:"domcontentloaded"});
 await begin();
 log("Guest: PTY, architecture, native CLI setpoint and service-mode writes");
 await cli(cliState+[
   'test "$(uname -m)" = aarch64 && test "$(getconf LONG_BIT)" = 64 || exit 1',
   'test "$(dpkg --print-architecture)" = arm64',
   'test "$(id -un)" = practice',
   'test "$(command -v aws)" = /usr/bin/aws',
   'test ! -e /opt/tenka-cli',
   'dpkg-query -S /usr/bin/aws | grep -Fx "awscli: /usr/bin/aws" >/dev/null',
   'aws --version | grep "^aws-cli/2[.]23[.]6 " >/dev/null',
   'test "$(pwd)" = /home/practice/fridge && test -s app/index.py || exit 1',
   'a ssm put-parameter --name "$ssm/setpoint" --type String --value 4 --overwrite >/dev/null',
   'a ssm put-parameter --name "$ssm/operations-mode" --type String --value kitchen-service --overwrite >/dev/null',
   ': >/tmp/e2e-guest-sentinel',
  ].join("\n"),"ARM64_CLI_OK");
 log("Stock CloudWatch in us-east-1");
 await page.locator("#awsTab").click();await home();
 await frame.locator('.console-home-service-list a[href="#/cloudwatch/logs?region=us-east-1"]').click();
 await link("/tenkacloud/keep-it-cold").click();
 await link("app.log").click();
 await frame.getByText(/setpoint changed to 70 C/).first().waitFor();
 await backHome();
 log("Stock S3: inert incident metadata and four blocking flags");
 await fromHome("s3");
 await link("tc-keep-it-cold-defense-browser-retained").click();
 await link("incident-report.txt").click();
 const modal=frame.getByRole("dialog");
 const note=await download(button("Download object",modal),512);
 const match=/^Access key ID: (SIMK[A-F0-9]{16})$/m.exec(note);
 assert.ok(match&&note.includes("This record contains no signing credential.")&&note.includes("IAM user: tc-keep-it-cold-operations"));
 const inert=match[1];
 await modal.waitFor({state:"hidden"});
 await tab("Permissions").click();await button("Edit").click();
 const all=frame.getByRole("checkbox",{name:"Block all public access",exact:true});
 assert.ok(!await all.isChecked());
 await frame.getByText("Block all public access",{exact:true}).click();
 assert.ok(await all.isChecked());
 await button("Save changes").click();await modal.locator("input").fill("confirm");
 await button("Confirm",modal).click();
 await modal.waitFor({state:"hidden"});
 await tab("Objects").click();await link("incident-report.txt").waitFor();
 await tab("Permissions").click();await button("Edit").click();
 assert.ok(await all.isChecked());await button("Cancel").click();
 await backHome();
 log("Stock Lambda: download, edit one line, deploy, reopen and compare source");
 await fromHome("lambda");await link("keep-it-cold-controller").click();await tab("Code").click();
 const editor=frame.locator(".lambda-python-editor .cm-content[contenteditable='plaintext-only']");
 await editor.waitFor();
 const original=await download(button("Download source"),16384);
 const repaired=original.replace(/^ {4}# query = /m,"    query = ").trimEnd()+"\n";
 assert.ok(original!==repaired&&hash(repaired)==="2d19df10b61fc00a0174a172fa8db6a4a71a56b1b069ee0572b1c7545d0df13e");
 await editor.click();await page.keyboard.press("Control+a");await page.keyboard.insertText(repaired);
 await frame.getByText("Changes not deployed",{exact:true}).waitFor();
 await button("Deploy code").click();
 await frame.getByText("Function code deployed.",{exact:true}).first().waitFor();
 await backHome();await fromHome("lambda");await link("keep-it-cold-controller").click();await tab("Code").click();
 await editor.waitFor();assert.ok((await download(button("Download source"),16384)).trimEnd()===repaired.trimEnd());
 await backHome();
 log("Lambda and S3 repaired, IAM still active: partial state must not win");
 await noClear();
 assert.equal(await page.locator("#kitchenEffect").getAttribute("data-tone"),"good");
 log("Stock IAM: enter Roles and verify executor is visible");
 await page.locator("#awsTab").click();await fromHome("iam");
 await link("executor").waitFor();
 log("Stock IAM: visible Users navigation from the initial Roles view");
 await button("Users").or(link("Users")).first().click();
 log("Stock IAM: open the incident user's security credentials");
 await button("tc-keep-it-cold-operations").click();
 log("Stock IAM: exact item becomes inactive, sibling stays active");
 const rows=frame.locator("tr").filter({hasText:/SIMK[A-F0-9]{16}/});
 const affected=rows.filter({hasText:inert});
 await button("Deactivate",affected).waitFor();assert.equal(await rows.count(),2);
 assert.equal(await button("Deactivate").count(),2);
 await button("Deactivate",affected).click();
 await button("Activate",affected).waitFor();
 assert.equal(await button("Deactivate").count(),1);
 log("Verify normal completion and displayed result");
 await page.locator("#fridgeTab").click();await page.locator("#verifyPractice").click();
 await page.locator("#roundResult").waitFor({state:"visible",timeout:55000});
 assert.equal(await page.locator("#roundResultTitle").textContent(),"You kept the restaurant open");
 await page.locator("#roundTimeMetric").waitFor({state:"visible"});
 assert.equal(await page.locator('#roundChecks li[data-tone="good"]').count(),5);
 assert.equal(await page.locator('#roundChecks li[data-tone="bad"]').count(),0);
 const clearTime=await page.locator("#roundTime").textContent();
 const displayedTime=/^(\d+)m ([0-5]\d)s$/.exec(clearTime);
 assert.ok(displayedTime, "Clear time matches the English game UI");
 const elapsed=Number(displayedTime[1])*60+Number(displayedTime[2]);
 assert.ok(elapsed>0&&elapsed<180,"Completed inside the three-minute game limit");
 console.log("Verified normal scored recovery within the game limit.");
 await page.locator("#viewGameBoard").click();
 // Outside the three-minute round, so a slow host cannot fail the scored recovery.
 for(const {marker,script} of defenseWrites(inert)){
  log("Participant CLI with default settings, after the round ends: "+marker);
  await cli(script,marker);
 }
 log("Independent participant CLI: read back S3 and IAM after the round ends");
 await cli(cliState+[
   'test -e /tmp/e2e-guest-sentinel',
   'aws --version | grep "^aws-cli/2[.]23[.]6 " >/dev/null',
   'test "$(s3flags)" = "True True True True"',
   'rows=$(keylist)',
   'printf "%s\\n" "$rows" | awk -v id='+inert+' \u0027$1==id && $2=="Inactive"{a++} $1!=id && $2=="Active"{b++} END {exit !(NR==2 && a==1 && b==1)}\u0027',
  ].join("\n"),"VERIFIED_PERSISTED_DEFENSES_OK");
 log("Stock CloudTrail: the change made with the leaked key, the player's own changes, and the same history in the CLI");
 await page.locator("#awsTab").click();await backHome();await fromHome("cloudtrail?region=us-east-1");
 const events=frame.locator("tbody tr");
 const lookup=async(attribute,value)=>{
  await frame.getByRole("button",{name:/^Lookup attribute/}).click();
  await frame.getByRole("option",{name:attribute,exact:true}).click();
  await frame.getByRole("textbox",{name:"Attribute value",exact:true}).fill(value);
  await button("Look up events").click();
 };
 await lookup("AccessKeyId",inert);
 await frame.getByText("(2)",{exact:true}).waitFor();
 await frame.getByRole("button",{name:/^Open the record of UpdateFunctionCode20150331v2 /}).click();
 const record=JSON.parse(await frame.locator("pre").textContent());
 assert.equal(record.sourceIPAddress,"203.0.113.77");
 assert.equal(record.userIdentity.accessKeyId,inert);
 assert.equal(record.requestParameters.functionName,"keep-it-cold-controller");
 // Five starting records, five changes in the round and five by the CLI after it.
 await lookup("ReadOnly","false");
 await frame.getByText("(15)",{exact:true}).waitFor();
 const shown=await events.allInnerTexts();
 assert.equal(shown.filter(row=>/\bfridge-(participant|repair)\b/.test(row)).length,10);
 await cli(sameHistory(shown.map(row=>/[0-9a-f-]{36}\s*$/.exec(row)[0].trim())),"SAME_HISTORY_OK");
 log("Fresh guest: assert no reused iframe, setpoint, defense flags, IAM or earlier local files");
 const old=await page.locator("#verifyPractice").elementHandle();
 await page.locator("#start").click();await page.waitForFunction(el=>!el.isConnected,old,{timeout:45000});
 await begin();
 assert.equal(await page.locator("iframe").count(),0);
 await cli(cliState+[
   'test ! -e /tmp/e2e-guest-sentinel',
   'test "$(a ssm get-parameter --name "$ssm/setpoint" --query Parameter.Value --output text)" = 70',
   'test "$(s3flags)" = "False True True True"',
   'test "$(changes | wc -l)" = 5',
   'rows=$(keylist); printf "%s\\n" "$rows" | awk \u0027$2=="Active"{n++} END {exit !(NR==2 && n==2)}\u0027',
  ].join("\n"),"FRESH_STATE_OK");
 await noClear();
 assert.equal(errors.length,0);assert.equal(outside.length,0);assert.equal(missing.length,0);
 await browser.close();
 browser=undefined;
 writeFileSync(join(work,"browser-pass.json"), JSON.stringify({
   candidate: expected,
   hostArch: host,
   guestArch: "aarch64",
   checks: [
    "actual-routed-https-responses-and-isolation",
    "cold-expanded-exact-archive",
    "complete-defensive-browser-journey",
   ],
   releaseReady: false,
 })+"\n", { flag: "wx", mode: 0o600 });
 console.log("PASS: Linux " + host + " host, Debian ARM64 guest and AWS CLI, exact routed archive, recovery, readback and retry");
}catch{
 // Error strings, response bodies, terminal output and downloaded contents
 // can contain runtime information; only static phase and counts are logged.
 console.error("FAIL:",phase,JSON.stringify({
   pageErrors:errors.length, blockedExternalRequests:outside.length, badStatusCount:missing.length,
 }));
 process.exitCode=1;
}finally{
 await browser?.close();
 proxy.close();
}
