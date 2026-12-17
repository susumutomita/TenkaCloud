import assert from "node:assert/strict";
import test from "node:test";
import { iamAction, isIAMAction } from "./arm64-console-iam-request.mjs";

const user = "tc-keep-it-cold-operations";
const id = "SIMK0123456789ABCDEF";
const headers = {
  "X-Simulator-Principal": "fridge-participant",
  "Content-Type": "application/x-www-form-urlencoded",
  "X-Simulator-Service": "iam",
};
const query = (action, fields) => ({
  method: "POST",
  headers,
  body: new URLSearchParams({ Action: action, Version: "2010-05-08", ...fields }),
});
const disable = { UserName: user, AccessKeyId: id, Status: "Inactive" };

test("stock IAM Query reads and deactivation become bounded commands", () => {
  for (const [request, expected] of [
    [query("ListRoles", { MaxItems: "100" }), "iam-roles"],
    [query("ListUsers", { MaxItems: "100" }), "iam-users"],
    [query("ListAccessKeys", { UserName: user, MaxItems: "100" }), "iam-keys"],
    [query("UpdateAccessKey", disable), "iam-deactivate:" + id],
  ]) {
    assert.equal(iamAction("/", request), expected);
    assert.equal(isIAMAction(expected), true);
  }
  assert.equal(iamAction("/", { headers: { "X-Simulator-Service": "logs" } }), undefined);
});

test("unknown fields, repeated values and changes outside the exercise are denied", () => {
  const valid = query("UpdateAccessKey", disable);
  const duplicate = query("UpdateAccessKey", disable);
  duplicate.body.append("Status", "Inactive");
  assert.equal(iamAction("/?extra", valid), null);
  for (const request of [
    duplicate,
    { ...valid, method: "GET" },
    { ...valid, headers: { ...headers, "X-Simulator-Principal": "other" } },
    { ...valid, headers: { ...headers, "X-Simulator-Region": "unknown" } },
    { ...valid, headers: { ...headers, "Content-Type": "text/plain" } },
    { ...valid, body: valid.body.toString() },
    { ...valid, body: { toString: () => valid.body.toString() } },
    query("UpdateAccessKey", { ...disable, Status: "Active" }),
    query("UpdateAccessKey", { ...disable, AccessKeyId: "not-an-exercise-id" }),
    query("UpdateAccessKey", { ...disable, UserName: "unrelated" }),
    query("UpdateAccessKey", { ...disable, Version: "other" }),
    query("UpdateAccessKey", { ...disable, Extra: "a" }),
    query("ListUsers", { MaxItems: "100", Marker: "extended" }),
    query("ListAccessKeys", { UserName: "other", MaxItems: "100" }),
    query("ListRoles", { MaxItems: "1" }),
    query("DeleteRole", { RoleName: "executor" }),
  ]) assert.equal(iamAction("/", request), null);
  for (const action of [null, [], "iam-activate:" + id, "iam-deactivate:" + id + "\n",
    "iam-deactivate:" + id.toLowerCase(), "iam-deactivate:", "iam-write"]) {
    assert.equal(isIAMAction(action), false);
  }
});
