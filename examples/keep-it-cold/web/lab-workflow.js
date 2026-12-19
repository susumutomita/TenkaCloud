export const newLab = () => ({ login: false, app: false, ops: false, preserved: false });
const cloud = new Set(["app-fix", "ops-fix", "bucket-private", "check"]);
const device = new Set(["local-cool"]);
export function mayAct(lab, action) {
  if (device.has(action)) return true;
  if (!cloud.has(action) || !lab.login) return false;
  if (action === "app-fix") return lab.app;
  if (action === "ops-fix" || action === "bucket-private") return lab.ops && lab.preserved;
  return true;
}
const commandAliases = new Map(
  Object.entries({
    "audit app": "app",
    "cat /var/log/fridge/app.log": "app",
    "cat logs/app.log": "app",
    "audit ops": "ops",
    "cat /var/log/fridge/changes.log": "ops",
    "cat logs/aws-changes.log": "ops",
    "fridge cool 4": "cool",
    ls: "root",
    "ls logs": "files",
    "ls /var/log/fridge/": "files",
    "ls app": "app-files",
    "cat app/query.js": "source",
    "edit app/query.js": "edit",
    "cat deploy.sh": "script",
    "./deploy.sh": "deploy",
    logs: "logs",
    status: "status",
    help: "help",
    clear: "clear",
  }),
);
export function inquiry(raw) {
  const value = raw.normalize("NFKC").trim().toLowerCase().replace(/\s+/g, " ");
  if (/^logs evt-\d{2}$/.test(value)) return "event";
  return commandAliases.get(value) ?? null;
}

const commands = [
  "fridge cool 4",
  "logs",
  "status",
  "ls app",
  "ls logs",
  "cat app/query.js",
  "edit app/query.js",
  "cat logs/app.log",
  "cat logs/aws-changes.log",
  "./deploy.sh",
  "ls /var/log/fridge/",
  "cat /var/log/fridge/app.log",
  "cat /var/log/fridge/changes.log",
  "audit app",
  "audit ops",
  "help",
  "clear",
];
export function completions(raw) {
  const prefix = raw.normalize("NFKC").toLowerCase().trimStart().replace(/\s+/g, " ");
  return prefix
    ? commands.filter((command) => command.startsWith(prefix) && command !== prefix)
    : [];
}

const gameActions = new Set([
  "start",
  "tick",
  "reset",
  "local-cool",
  "app-fix",
  "ops-fix",
  "bucket-private",
  "check",
]);
export const acceptsInGame = (action) => gameActions.has(action);
