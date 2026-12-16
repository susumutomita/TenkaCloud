// Run exactly once in a freshly booted guest, before opening any participant
// terminal. Only the editable working copy is owned by the participant. This
// method never handles cloud credentials or starts a network listener.
export const arm64Workspace = "/home/practice/fridge";

export async function prepareArm64Workspace(guest, signal) {
  const checked = async (file, args, user = "root") => {
    signal?.throwIfAborted();
    const result = await guest.command(file, args, { user });
    signal?.throwIfAborted();
    if (result.exitCode !== 0) throw new Error("ARM64 practice workspace could not be prepared");
  };
  await checked("/usr/sbin/useradd", ["--create-home", "--shell", "/bin/sh", "practice"]);
  await checked("/usr/bin/install", ["-d", "-m", "0700", "-o", "practice", arm64Workspace, arm64Workspace + "/app"]);
  await checked("/usr/bin/install", [
    "-m", "0600", "-o", "practice",
    "/mnt/tenka-practice/starter-controller.py", arm64Workspace + "/app/index.py",
  ]);
  await checked("/usr/bin/test", ["-w", arm64Workspace + "/app/index.py"], "practice");
  await checked("/usr/bin/ln", ["-s", "/var/lib/tenka-fridge-logs", arm64Workspace + "/logs"]);
  return arm64Workspace;
}
