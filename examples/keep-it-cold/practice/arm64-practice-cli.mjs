// Only the local browser Linux guest runs these fixed install commands. No
// credentials leave that guest; its owner and practice user have separate UIDs.
export async function prepareArm64PracticeCLI(guest, signal) {
  const root = "/home/practice";
  const opt = "/opt/tenka-cli";
  const mounted = "/mnt/tenka-practice";
  const checked = async (file, args, user = "root") => {
    signal?.throwIfAborted();
    const result = await guest.command(file, args, { user });
    signal?.throwIfAborted();
    if (result.exitCode !== 0) throw new Error("Could not prepare the isolated ARM64 practice CLI");
  };
  await checked("/usr/bin/install", ["-d", "-m", "0755", opt]);
  await checked("/usr/bin/tar", ["-xzf", mounted + "/aws-dist.tar.gz", "-C", opt]);
  // AWS CLI's launcher resolves its runtime relative to the symlink target.
  await checked("/usr/bin/ln", ["-s", opt + "/dist/aws", "/usr/local/bin/aws"]);
  await checked("/usr/bin/install", ["-m", "0755", mounted + "/zip-arm64", "/usr/local/bin/zip"]);
  await checked("/bin/sh", [mounted + "/arm64-provision-repair-profile.sh"], "simhost");
  await checked("/usr/bin/install", ["-d", "-m", "0700", "-o", "practice", root + "/.aws"]);
  await checked("/usr/bin/install", ["-m", "0600", "-o", "practice",
    "/home/simhost/practice-cli-credentials", root + "/.aws/credentials"]);
  await checked("/usr/bin/install", ["-m", "0600", "-o", "practice",
    mounted + "/arm64-practice-aws-config", root + "/.aws/config"]);
  await checked("/usr/bin/rm", ["-f", "/home/simhost/practice-cli-credentials"], "simhost");
  // Check the ordinary aws executable/profile works at the native loopback,
  // without relying on a special terminal input filter or a command rewrite.
  await checked("/usr/bin/env", ["AWS_EC2_METADATA_DISABLED=true", "AWS_PAGER=", "AWS_MAX_ATTEMPTS=1",
    "/usr/local/bin/aws", "--cli-connect-timeout", "4", "--cli-read-timeout", "10", "ssm", "get-parameter",
    "--name", "/tc-keep-it-cold-defense-browser/setpoint", "--query", "Parameter.Value"], "practice");
}
