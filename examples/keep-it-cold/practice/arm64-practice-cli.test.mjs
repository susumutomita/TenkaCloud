import assert from "node:assert/strict";
import test from "node:test";
import { prepareArm64PracticeCLI } from "./arm64-practice-cli.mjs";

test("CLI preparation keeps bootstrap privileged but gives practice only its own scoped profile", async () => {
  const calls = [];
  const guest = { async command(file, args, options) {
    calls.push({file, args, user: options.user});
    return { exitCode: 0 };
  } };
  await prepareArm64PracticeCLI(guest);
  assert.deepEqual(calls.find(call => call.file === "/bin/sh"), {
    file: "/bin/sh",
    args: ["/mnt/tenka-practice/arm64-provision-repair-profile.sh"],
    user: "simhost",
  });
  const profile = calls.find(call => call.args.includes("/home/practice/.aws/credentials"));
  assert.deepEqual(profile.args.slice(0, 4), ["-m", "0600", "-o", "practice"]);
  assert.equal(calls.at(-1).user, "practice");
  assert.ok(calls.at(-1).args.includes("/usr/local/bin/aws"));
  assert.ok(calls.every(call => !call.args.some(arg => arg.endsWith("/server-token"))));
});

test("failed bootstrap does not give practice access to the owner profile", async () => {
  const calls = [];
  const guest = { async command(file, args) {
    calls.push(args);
    return { exitCode: file === "/bin/sh" ? 1 : 0 };
  } };
  await assert.rejects(prepareArm64PracticeCLI(guest), /isolated ARM64 practice CLI/);
  assert.ok(!calls.some(args => args.includes("/home/practice/.aws/credentials")));
});
