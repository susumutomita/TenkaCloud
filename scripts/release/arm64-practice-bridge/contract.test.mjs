import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, mkdir, open, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { proxyOptions, relayable } from "./https-proxy.mjs";
import { defenseWrites, sameHistory, shellScript } from "./participant-cli.mjs";
import { verifyRouted } from "./routed-proof.mjs";

const hash = (data) => createHash("sha256").update(data).digest("hex");

test("loopback static routing never forwards auth, cookies, or an arbitrary host", () => {
  const headers = { range: "bytes=0-10", authorization: "not sent", cookie: "not sent", host: "elsewhere.invalid" };
  assert.deepEqual(proxyOptions({ method: "GET", url: "/keep-it-cold/arm64-image?kwb=local", headers }, 8789),
    { method: "GET", hostname: "127.0.0.1", port: 8789, path: "/keep-it-cold/arm64-image?kwb=local",
      headers: { host: "127.0.0.1:8789", range: "bytes=0-10" } });
  for (const url of ["/api/recovery", "/keep-it-cold/../elsewhere", "https://elsewhere.invalid/keep-it-cold/"]) {
    assert.equal(proxyOptions({ method: "GET",url,headers },8789),null);
  }
  assert.equal(proxyOptions({ method: "POST", url: "/keep-it-cold/", headers },8789),null);
});

test("the loopback proxy passes on the Pages redirect of a .html page, and no other way out", () => {
  const answer = (statusCode, location) => relayable({ statusCode, headers: location === undefined ? {} : { location } });
  assert.ok(answer(200) && answer(206) && answer(304) && answer(404));
  assert.ok(answer(308, "/keep-it-cold/practice/arm64-e2e-proof/arm64-console"));
  for (const location of [undefined, "/", "/api/recovery", "/keep-it-cold/../api/recovery", "//elsewhere.invalid/keep-it-cold/",
    "https://elsewhere.invalid/keep-it-cold/"]) {
    assert.equal(answer(308, location), false, String(location));
  }
});

test("guest proof fails closed on a different aws executable with no /opt CLI", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "cold-cli-test-only-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const alternate = join(root, "aws");
  await writeFile(alternate, "#!/bin/sh\nexit 0\n", { mode: 0o700 });

  // Assert the command shape from the journal without executing source text.
  const checks = ['test "$(command -v aws)" = /usr/bin/aws', 'test ! -e /opt/tenka-cli'];
  const journey = await readFile(new URL("./journey.mjs", import.meta.url), "utf8");
  assert.ok(journey.includes(checks.map((line) => "   '" + line + "',").join("\n")));
  const shell = `set -eu
test() {
  if [ "$#" = 3 ] && [ "$1" = '!' ] && [ "$2" = '-e' ] && [ "$3" = '/opt/tenka-cli' ]; then
    return 0
  fi
  command test "$@"
}
`;
  // Simulate only absence of /opt; the real /bin/sh resolves aws from PATH,
  // evaluates the other test and applies errexit to the production checks.
  const run = (body) => spawnSync("/bin/sh", ["-c", shell + body], {
    env: { PATH: root }, encoding: "utf8",
  });
  const control = run('test ! -e /opt/tenka-cli\ncommand -v aws\n');
  assert.equal(control.status, 0);
  assert.equal(control.stdout.trim(), alternate);
  const proof = run(checks.join("\n") + "\nprintf 'TEST-ONLY-CLI-PASS\\n'\n");
  assert.equal(proof.status, 1);
  assert.equal(proof.stdout, "");
});

test("each isolated runner receives every module of the browser journey", async () => {
  const modules = async (url) => {
    const source = await readFile(url, "utf8");
    const local = [...source.matchAll(/from "(\.\/[a-z-]+\.mjs)"/g)].map((match) => new URL(match[1], import.meta.url));
    return [url, ...(await Promise.all(local.map(modules))).flat()];
  };
  for (const [entry, runner] of [
    ["./browser-flow.mjs", "./browser.sh"],
    ["../arm64-practice-qualification/play.mjs", "../arm64-practice-qualification/play.sh"],
  ]) {
    const needed = (await modules(new URL(entry, import.meta.url))).map((url) => url.pathname.split("/").at(-1).slice(0, -4));
    const copied = /cp "\$scripts"\/\{([a-z,-]+)\}\.mjs/.exec(await readFile(new URL(runner, import.meta.url), "utf8"));
    assert.deepEqual([...copied[1].split(","), entry.split("/").at(-1).slice(0, -4)].filter((name, i, all) => all.indexOf(name) === i).sort(),
      [...new Set(needed)].sort());
  }
});

test("CLI writes fail when S3, IAM or Lambda refuses or ignores the ordinary command", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "cold-cli-test-only-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const key = "SIMK0123456789ABCDEF";
  await mkdir(join(root, "app"));
  await writeFile(join(root, "app", "index.py"), "test only\n");
  await writeFile(join(root, "zip"), "#!/bin/sh\nexit 0\n", { mode: 0o700 });
  // Answers only the calls the scripts make. FAULT names the service that misbehaves.
  await writeFile(join(root, "aws"), `#!/bin/sh
shift 2
[ "$FAULT" = "$1-refused" ] && { echo NotImplemented >&2; exit 254; }
save() { [ "$FAULT" = "$1-ignored" ] || printf '%s' "$2" >"$STATE/$1"; }
case "$1 $2" in
  "s3api put-public-access-block") case "$*" in *BlockPublicAcls=true*) save s3api True;; *) save s3api False;; esac;;
  "s3api get-public-access-block") printf '%s\\tTrue\\tTrue\\tTrue\\n' "$(cat "$STATE/s3api")";;
  "iam update-access-key") for last; do :; done; save iam "$last";;
  "iam list-access-keys") printf 'SIMKFEDCBA9876543210\\tActive\\n${key}\\t%s\\n' "$(cat "$STATE/iam")";;
  "lambda get-function-configuration") cat "$STATE/lambda";;
  "lambda update-function-code") save lambda sent; echo sent;;
  *) exit 2;;
esac
`, { mode: 0o700 });
  const run = async (fault) => {
    const state = await mkdtemp(join(root, "state-"));
    // What the console leaves behind when the round ends.
    await Promise.all(Object.entries({ s3api: "True", iam: "Inactive", lambda: "repaired" })
      .map(([name, value]) => writeFile(join(state, name), value)));
    const failed = defenseWrites(key).filter(({ marker, script }) => {
      const body = shellScript(script, marker);
      assert.ok(Buffer.from(body).toString("base64").length < 3600);
      const result = spawnSync("/bin/sh", ["-c", body], {
        cwd: root, encoding: "utf8", env: { PATH: `${root}:/usr/bin:/bin`, STATE: state, FAULT: fault },
      });
      assert.equal(result.status === 0, result.stdout.split("\n").includes(marker));
      return result.status !== 0;
    });
    return failed.map(({ marker }) => marker);
  };
  assert.deepEqual(await run(""), []);
  for (const [service, marker] of [["s3api", "S3_WRITE_OK"], ["iam", "IAM_WRITE_OK"], ["lambda", "LAMBDA_WRITE_OK"]]) {
    for (const fault of ["refused", "ignored"]) assert.deepEqual(await run(`${service}-${fault}`), [marker]);
  }
});

test("the CLI history must be the one the console shows, in the same order", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "cold-cli-test-only-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await writeFile(join(root, "aws"), '#!/bin/sh\n[ "$3 $4" = "cloudtrail lookup-events" ] || exit 2\nprintf "$EVENTS"\n', { mode: 0o700 });
  const passes = (events) => spawnSync("/bin/sh", ["-c", shellScript(sameHistory(["e2", "e1"]), "SAME")], {
    encoding: "utf8", env: { PATH: `${root}:/usr/bin:/bin`, EVENTS: events },
  }).stdout.split("\n").includes("SAME");
  assert.ok(passes("e2\\ne1\\n"));
  for (const events of ["e1\\ne2\\n", "e2\\n", "e3\\ne2\\ne1\\n", ""]) assert.ok(!passes(events), events);
});

test("exact routed proof rejects wrong bytes, absent headers or non-206 range", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "cold-route-test-only-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const origin = "https://127.0.0.1:30000";
  const step = 4 * 1024 * 1024;
  const length = step + 120;
  const first = Buffer.from("ends!");
  const second = Buffer.from("first0123456");
  const disk = join(root, "disk");
  await mkdir(join(disk, "arm64-parts"), { recursive: true });
  const a = await open(join(disk, "arm64-parts", "a.part"), "w");
  await a.write(first, 0, first.length, step - 5);
  await a.close();
  await writeFile(join(disk, "arm64-parts", "b.part"), second);
  await writeFile(join(disk, "arm64-disk-manifest.json"), JSON.stringify({ byteLength: length, hashes: ["a", "b"] }));
  const assets = { "arm64-assets.json": "test only manifest", "arm64-practice.mjs": "test only JS", "embedded-console.js": "test only UI" };
  const manifest = JSON.stringify({ files: Object.fromEntries(Object.entries(assets).map(([k,v])=>["runtime/"+k,hash(v)])) });
  await writeFile(join(root, "release-manifest.json"), manifest);
  const pin = hash(manifest);
  const selector = "practice/arm64-" + pin.slice(0, 20) + "/";
  const prefix = "/keep-it-cold/";
  let fault = "";
  t.mock.method(globalThis, "fetch", async (url, options) => {
    assert.ok(url.startsWith(origin + prefix));
    assert.equal(options.redirect, "error");
    const path = new URL(url).pathname.slice(prefix.length);
    if (path === "") return new Response(null, {headers: {
      "cross-origin-opener-policy": fault === "header" ? "unsafe-none" : "same-origin",
      "cross-origin-embedder-policy": "require-corp",
    }});
    if (path === "practice-config.js") return new Response(
      'export const practiceHref = "./' + selector + '";\nexport const practiceEntry = "arm64-practice.mjs";\n');
    if (path.startsWith(selector)) return new Response(fault === "js" ? "other bytes" : assets[path.slice(selector.length)]);
    assert.equal(path, "arm64-image");
    if (options.method === "HEAD") return new Response(null, { headers: {
      "content-length": String(length), "accept-ranges": "bytes", "cross-origin-resource-policy": "same-origin",
    } });
    if (options.headers.Range.endsWith("-")) return new Response("none", { status: 416, headers: {
      "content-range": `bytes */${length}`,
    } });
    const data = fault === "body" ? Buffer.alloc(17) : Buffer.concat([first,second]);
    return new Response(data, { status: fault === "range" ? 200 : 206, headers: {
      "content-range": `bytes ${step - 5}-${step + 11}/${length}`, "content-length": "17",
    } });
  });
  await verifyRouted(origin,root,pin);
  for (fault of ["header","js","range","body"]) await assert.rejects(verifyRouted(origin,root,pin));
});
