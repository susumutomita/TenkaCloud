export const newLab = () => ({
  login: false,
  app: false,
  ops: false,
  preserved: false,
  evidenceKey: null,
});
const keyIds = ["TRAINING-KEY-01", "TRAINING-KEY-02", "TRAINING-KEY-03"];
export function investigationRecords(checkpoint, round = 0) {
  if (!checkpoint) return [];
  const incidentKey = keyIds[round % keyIds.length];
  const otherKeys = keyIds.filter((id) => id !== incidentKey);
  const update = {
    t: checkpoint.t,
    operation: "UpdateFunctionCode",
    resource: "inventory-search",
    key: incidentKey,
  };
  const read = {
    t: checkpoint.t,
    operation: "GetFunction",
    resource: "inventory-search",
    key: otherKeys[1],
  };
  return [
    {
      id: "a",
      t: Math.max(0, checkpoint.t - 2),
      operation: "UpdateFunctionCode",
      resource: "dashboard",
      key: otherKeys[0],
    },
    { id: "b", ...(round % 2 === 0 ? update : read) },
    { id: "c", ...(round % 2 === 0 ? read : update) },
  ];
}
// These sources share the game clock, but a device reading is not a CloudTrail event.
export function investigationTimeline(checkpoint, round, operations, setpoints) {
  const recurrenceIndex = setpoints.findIndex(
    (change) => change.t === checkpoint?.t && change.by === "unknown" && change.to === 70,
  );
  return [
    ...investigationRecords(checkpoint, round).map((record) => ({
      ...record,
      source: "cloudtrail",
      // Record the AWS operation immediately before the resulting fridge change.
      order: recurrenceIndex < 0 ? 0 : recurrenceIndex * 2 + 0.5,
    })),
    ...operations.map((operation, index) => ({
      ...operation,
      id: `operation-${index}`,
      source: "operator",
      order: (operation.seenSetpoints ?? 0) * 2,
    })),
    ...setpoints.map((reading, index) => ({
      ...reading,
      id: `setpoint-${index}`,
      source: "fridge",
      order: index * 2 + 1,
    })),
  ].sort((a, b) => a.t - b.t || a.order - b.order);
}
export function preserveInvestigation(lab, records, selectedId, incidentTick) {
  if (!lab.ops || lab.preserved) return false;
  const record = records.find(({ id }) => id === selectedId);
  if (
    !record ||
    record.t !== incidentTick ||
    record.operation !== "UpdateFunctionCode" ||
    record.resource !== "inventory-search"
  )
    return false;
  lab.preserved = true;
  lab.evidenceKey = record.key;
  return true;
}
export const matchesInvestigatedKey = (lab, key) =>
  lab.preserved && Boolean(lab.evidenceKey) && key === lab.evidenceKey;

const cloud = new Set(["app-fix", "ops-fix", "bucket-private", "check"]);
const device = new Set(["local-cool"]);
export function mayAct(lab, action) {
  if (device.has(action)) return true;
  if (!cloud.has(action) || !lab.login) return false;
  if (action === "app-fix") return lab.app;
  if (action === "ops-fix" || action === "bucket-private")
    return lab.ops && lab.preserved && Boolean(lab.evidenceKey);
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
