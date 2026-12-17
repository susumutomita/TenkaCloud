// Only the local browser Linux guest runs these fixed bootstrap commands. No
// credentials leave that guest; its owner and practice user have separate UIDs.
export async function prepareArm64PracticeCLI(guest, signal) {
  const root = "/home/practice";
  const mounted = "/mnt/tenka-practice";
  const checked = async (file, args, user = "root") => {
    signal?.throwIfAborted();
    const result = await guest.command(file, args, { user });
    signal?.throwIfAborted();
    if (result.exitCode !== 0) throw new Error("Could not prepare the isolated ARM64 practice CLI");
    return result;
  };
  // The native CLI comes from the verified Debian disk, never a download or
  // an installer in the guest payload. Reject an old disk before creating profiles.
  const cliPackage = await checked("/usr/bin/dpkg-query", ["-W", "-f=${Version}", "awscli"], "practice");
  if (cliPackage.stdout?.trim() !== "2.23.6-1") throw new Error("Unexpected Debian AWS CLI package");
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
  await checked("/usr/bin/env", ["-i", "HOME=" + root, "PATH=/usr/bin:/bin",
    "AWS_CONFIG_FILE=" + root + "/.aws/config", "AWS_SHARED_CREDENTIALS_FILE=" + root + "/.aws/credentials",
    "AWS_EC2_METADATA_DISABLED=true", "AWS_PAGER=", "AWS_MAX_ATTEMPTS=1",
    "/usr/bin/aws", "--endpoint-url", "http://127.0.0.1:4566",
    "--cli-connect-timeout", "4", "--cli-read-timeout", "10", "ssm", "get-parameter",
    "--name", "/tc-keep-it-cold-defense-browser/setpoint", "--query", "Parameter.Value"], "practice");
}
