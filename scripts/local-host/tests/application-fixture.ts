import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/**
 * A simulator that answers only the two CloudFormation reads the host makes. It serves the
 * stacks of `stacks.json` in the working directory, two per page, over HTTPS with a certificate
 * of its own, and writes the AWS SDK files as the real one does.
 */
const SIMULATOR = `#!${process.execPath}
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const directory = process.argv[process.argv.indexOf("--aws-sdk-dir") + 1];
const certificate = readFileSync(join(import.meta.dir, "cert.pem"), "utf8");
const stacks = () => {
  try { return JSON.parse(readFileSync("stacks.json", "utf8")); } catch { return []; }
};
const xml = (action, body) => new Response(
  \`<\${action}Response xmlns="http://cloudformation.amazonaws.com/doc/2010-05-15/"><\${action}Result>\${body}</\${action}Result></\${action}Response>\`,
  { headers: { "content-type": "text/xml" } });
const id = (name) => \`arn:aws:cloudformation:us-east-1:000000000000:stack/\${name}/1\`;
const server = Bun.serve({
  port: 0, hostname: "127.0.0.1",
  tls: { cert: certificate, key: readFileSync(join(import.meta.dir, "key.pem"), "utf8") },
  async fetch(request) {
    const query = new URLSearchParams(await request.text());
    const at = new Date(1_700_000_000_000).toISOString();
    if (query.get("Action") === "DescribeStackEvents") {
      const name = query.get("StackName").split("/")[1];
      return xml("DescribeStackEvents", \`<StackEvents><member><StackId>\${id(name)}</StackId><EventId>\${name}</EventId><StackName>\${name}</StackName><LogicalResourceId>\${name}</LogicalResourceId><ResourceType>AWS::CloudFormation::Stack</ResourceType><Timestamp>\${at}</Timestamp><ResourceStatus>CREATE_COMPLETE</ResourceStatus></member></StackEvents>\`);
    }
    const start = Number(query.get("NextToken") ?? 0);
    const all = stacks();
    const next = start + 2 < all.length ? \`<NextToken>\${start + 2}</NextToken>\` : "";
    return xml("DescribeStacks", \`<Stacks>\${all.slice(start, start + 2).map((stack) => \`<member><StackName>\${stack.name}</StackName><StackId>\${id(stack.name)}</StackId><StackStatus>\${stack.status}</StackStatus><CreationTime>\${at}</CreationTime><Outputs><member><OutputKey>Address</OutputKey><OutputValue>https://\${stack.name}.example.test</OutputValue></member></Outputs></member>\`).join("")}</Stacks>\${next}\`);
  },
});
writeFileSync(join(directory, "config"), "[default]\\nregion = us-east-1\\n");
writeFileSync(join(directory, "emulator_credentials"), "[default]\\naws_access_key_id = LOCAL\\naws_secret_access_key = synthetic\\n");
writeFileSync(join(directory, "ca.pem"), certificate);
writeFileSync(join(directory, "browser-pages"), "https://portal.example.test/\\n");
writeFileSync(join(directory, "open-browser"), "#!/bin/sh\\n");
writeFileSync(join(directory, "endpoint"), server.url.origin + "\\n");
`;

/** The application's own start script. It asks for the simulator exactly as a real one does. */
const START = `#!/bin/sh
set -eu
mkdir -p run/sdk
"$TENKA_SIMULATOR" --listen 127.0.0.1:0 --aws-sdk-dir "$PWD/run/sdk" &
simulator=$!
trap 'kill $simulator; echo stopped >> ended.log' EXIT
trap 'exit 130' INT TERM
echo "Starting as $COMPOSE_PROJECT_NAME"
[ -z "\${FAIL:-}" ] || { echo "The database image is missing" >&2; exit 3; }
cp first.json stacks.json
mkdir -p infrastructure/cdk.out
# Like the CDK: silent for longer than the host waits, with a lock that names its process.
sleep 1.5 &
echo $! > infrastructure/cdk.out/synth.lock
wait $!
rm infrastructure/cdk.out/synth.lock
echo '{"version":"1"}' > infrastructure/cdk.out/cdk.out
cp manifest.json infrastructure/cdk.out/manifest.json
sleep 0.3
cp deployed.json stacks.json
echo "Portal: https://portal.example.test/ (sign in as admin)"
wait
`;

export interface ApplicationFixture {
  readonly root: string;
  /** The application, which declares a `local` target and a CDK program. */
  readonly application: string;
  readonly simulator: string;
  readonly data: string;
  close(): void;
}

/** An application with this many stacks, and a simulator that it can start. */
export function applicationFixture(stackCount: number): ApplicationFixture {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "tenkacloud-application-")));
  const application = join(root, "Order Desk");
  const tools = join(root, "tools");
  const data = join(root, "data");
  for (const directory of [join(application, "infrastructure"), tools, data])
    mkdirSync(directory, { recursive: true, mode: 0o700 });
  const names = Array.from({ length: stackCount }, (_, index) => `desk-part-${index + 1}`);
  const write = (path: string, text: string) => writeFileSync(path, text);
  write(join(application, "Makefile"), "build:\n\ttrue\nlocal: build\n\t@sh start.sh\n");
  write(join(application, "start.sh"), START);
  write(join(application, "infrastructure", "cdk.json"), "{}");
  write(
    join(application, "manifest.json"),
    JSON.stringify({
      artifacts: Object.fromEntries(
        names.map((stackName) => [
          stackName,
          {
            type: "aws:cloudformation:stack",
            environment: "aws://000000000000/us-east-1",
            properties: { stackName },
          },
        ]),
      ),
    }),
  );
  const deployed = names.map((name) => ({ name, status: "CREATE_COMPLETE" }));
  write(join(application, "first.json"), JSON.stringify(deployed.slice(0, 1)));
  write(join(application, "deployed.json"), JSON.stringify(deployed));
  execFileSync(
    // eslint-disable-next-line sonarjs/no-os-command-from-path -- test certificate for loopback only
    "openssl",
    [
      ...["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"],
      ...["-subj", "/CN=simulator", "-addext", "subjectAltName=IP:127.0.0.1", "-days", "2"],
      ...["-keyout", join(tools, "key.pem"), "-out", join(tools, "cert.pem")],
    ],
    { stdio: "ignore" },
  );
  const simulator = join(tools, "simulator.mjs");
  write(simulator, SIMULATOR);
  chmodSync(simulator, 0o700);
  return {
    root,
    application,
    simulator,
    data,
    close: () => rmSync(root, { recursive: true, force: true }),
  };
}
