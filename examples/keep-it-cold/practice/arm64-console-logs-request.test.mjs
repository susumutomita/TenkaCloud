import assert from "node:assert/strict";
import test from "node:test";
import { createArm64LogsRequest } from "./arm64-console-logs-request.mjs";

const group = "/tenkacloud/keep-it-cold";
const makeRead = (action, body, region = "us-east-1") => ({
  method: "POST",
  headers: {
    "Content-Type": "application/x-amz-json-1.1",
    "X-Amz-Target": "Logs_20140328." + action,
    "X-Simulator-Service": "logs",
    "X-Simulator-Region": region,
  },
  body: JSON.stringify(body),
});

test("CloudWatch view sends only typed exercise reads to the participant session", async () => {
  const calls = [];
  const read = createArm64LogsRequest({
    readLogs: async (action) => {
      calls.push(action);
      return { events: [{ message: "native simulator receipt" }] };
    },
  });
  const groups = makeRead("DescribeLogGroups", { limit: 50 });
  const events = { logGroupName: group, logStreamName: "app.log", startFromHead: true, limit: 100 };
  await read("/", groups);
  await read("/", makeRead("DescribeLogStreams", { logGroupName: group, limit: 50 }));
  const result = await read("/", makeRead("GetLogEvents", events));
  assert.deepEqual(await result.json(), { events: [{ message: "native simulator receipt" }] });
  await read("/", makeRead("GetLogEvents", { ...events, logStreamName: "aws-changes.log" }));

  const invalid = [
    ["https://example.invalid/", groups],
    ["/", makeRead("DescribeLogGroups", { limit: 50 }, "ap-northeast-1")],
    ["/", makeRead("DeleteLogGroup", { logGroupName: group })],
    ["/", makeRead("GetLogEvents", { ...events, logStreamName: "other" })],
    // The event history is the CloudTrail page, not a log stream.
    ["/", makeRead("GetLogEvents", { ...events, logStreamName: "cloudtrail-events.log" })],
    ["/", makeRead("GetLogEvents", { ...events, nextToken: "cursor" })],
  ];
  for (const [path, options] of invalid) await assert.rejects(read(path, options), /only reads/);
  await assert.rejects(read("/", { ...groups, signal: AbortSignal.abort() }), { name: "AbortError" });
  assert.deepEqual(calls, ["log-groups", "log-streams", "log-app", "log-changes"]);
});
