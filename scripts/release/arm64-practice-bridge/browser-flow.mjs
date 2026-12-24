import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {startProxy} from "./https-proxy.mjs";
import {playDefensiveJourney} from "./journey.mjs";
import {verifyRouted} from "./routed-proof.mjs";
import {createHash} from "node:crypto";
import {chromium} from "playwright";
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
let browser,phase="launch";
const seen={errors:[],outside:[],missing:[]};
const log=name=>{phase=name;console.log(new Date().toISOString(),name)};
try{
 log("Actual HTTPS Pages Functions response, isolation and sealed bytes");
 await verifyRouted(origin,join(work,"cold"),expected.manifestSha256);
 log("Native Chromium sandbox on Linux " + host);
 browser=await chromium.launch({headless:true,chromiumSandbox:true,executablePath:exe});
 await playDefensiveJourney({browser,origin,log,seen});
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
   pageErrors:seen.errors.length, blockedExternalRequests:seen.outside.length, badStatusCount:seen.missing.length,
 }));
 process.exitCode=1;
}finally{
 await browser?.close();
 proxy.close();
}
