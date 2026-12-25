/**
 * [Problem Packs / Issue #2094] The store of installed packs, which only the previous AWS hosting
 * reads. `tenkacloud pack init` and `tenkacloud pack validate` are commands of the executable, see
 * `rust/crates/cli/src/pack.rs`.
 *
 * `runPackCli(args, write)` is a pure function over the argv tail and a line
 * sink, so it is fully testable without spawning a process. It dispatches the
 * offline subcommands:
 *   - `install <dir> [--store <dir>]` (#2094) → {@link installPack}: validate →
 *     snapshot → lock → dry-run compose (proves no duplicate-id conflict; does
 *     NOT activate). Atomic — an invalid install leaves no residue.
 *   - `install git <https-url> --commit <full-sha> [--subdir <path>]` (#2097) →
 *     {@link installGitPack}: fetch a PINNED, immutable commit over HTTPS into a
 *     temp dir, then validate → snapshot → lock just like a local install. The
 *     transport is injectable so the CLI runs offline; the lock records the repo
 *     URL + commit + subdir + digest with `sourceKind: "git"`.
 *   - `list [--store <dir>] [--json]` (#2094) → {@link listInstalledPacks}: reads
 *     ONLY the local lock + snapshot metadata; never shows snapshot fs paths.
 *   - `inspect <id@version> [--store <dir>] [--json]` (#2094) →
 *     {@link inspectPack}: manifest, digest, problem ids, runtimes, dep status.
 *   - `remove <id@version> [--store <dir>] [--pins <file>]` (#2094) →
 *     {@link removePack}: refused while a pin record references the revision.
 *   - `activate <id@version> --tenant <t> [--store <dir>]` (#2095) →
 *     {@link ActivationStore.activate}: activate an installed immutable revision
 *     for ONE tenant; refuses on a duplicate problem id / unavailable runtime /
 *     digest mismatch / not-installed.
 *   - `deactivate <id@version> --tenant <t> [--store <dir>]` (#2095) →
 *     {@link ActivationStore.deactivate}: deactivate a tenant's active revision;
 *     events already pinned to that revision are untouched (immutable catalog).
 *
 * There is deliberately NO `update` command: a new version is a separate install.
 * Every command is local + offline — no cloud / remote calls.
 *
 * Exit-code contract (shared by every subcommand):
 *   0 — success (installed / listed / inspected / removed)
 *   1 — refusal (validation failure / digest or compose conflict / not installed
 *       / pinned removal)
 *   2 — tool failure (bad usage / missing flag value)
 */

import * as fs from "node:fs";
import { z } from "zod";
import {
  type InstalledPackSummary,
  inspectPack,
  listInstalledPacks,
  type PackInspection,
  type PinPredicate,
  removePack,
} from "./lifecycle.js";
import { ActivationStore } from "./pack-activation.js";
import {
  INSTALL_USAGE,
  type LineWriter,
  type PackCliDeps,
  runInstall,
} from "./pack-cli-install.js";
import type { PackLockEntry } from "./snapshot.js";

export type { LineWriter, PackCliDeps } from "./pack-cli-install.js";

const EXIT_OK = 0;
const EXIT_VALIDATION_FAILURE = 1;
const EXIT_TOOL_FAILURE = 2;

const LIST_USAGE = "Usage: tenkacloud pack list [--store <dir>] [--json]";
const INSPECT_USAGE = "Usage: tenkacloud pack inspect <id@version> [--store <dir>] [--json]";
const REMOVE_USAGE = "Usage: tenkacloud pack remove <id@version> [--store <dir>] [--pins <file>]";
const ACTIVATE_USAGE = "Usage: tenkacloud pack activate <id@version> --tenant <t> [--store <dir>]";
const DEACTIVATE_USAGE =
  "Usage: tenkacloud pack deactivate <id@version> --tenant <t> [--store <dir>]";
const USAGE = [
  INSTALL_USAGE,
  LIST_USAGE,
  INSPECT_USAGE,
  REMOVE_USAGE,
  ACTIVATE_USAGE,
  DEACTIVATE_USAGE,
].join("\n");

/** Default snapshot store, relative to the CWD, for the lifecycle subcommands. */
const DEFAULT_STORE_DIR = ".tenkacloud/pack-store";

/**
 * The `--pins` file shape: a JSON array of `{ packId, version }` records that
 * model the event / deployment / activation references pinning a revision. Zod
 * validates the boundary so malformed input fails loudly rather than silently
 * treating every revision as unpinned.
 */
const PinRecordsSchema = z.array(
  z
    .object({
      packId: z.string().min(1),
      version: z.string().min(1),
    })
    .strict(),
);

/**
 * Run the `pack` CLI over an argv tail (everything after `pack`). Returns the
 * process exit code; all output goes through `write` so callers control the sink.
 * `deps` injects the Git transport so callers / tests stay offline.
 */
export function runPackCli(
  args: readonly string[],
  write: LineWriter,
  deps: PackCliDeps = {},
): number {
  const [subcommand, ...rest] = args;
  switch (subcommand) {
    case "install":
      return runInstall(rest, write, deps);
    case "list":
      return runList(rest, write);
    case "inspect":
      return runInspect(rest, write);
    case "remove":
      return runRemove(rest, write);
    case "activate":
      return runActivate(rest, write);
    case "deactivate":
      return runDeactivate(rest, write);
    default:
      // No `update` command exists in v1: a new version is a separate install.
      write(USAGE);
      return EXIT_TOOL_FAILURE;
  }
}

/**
 * Extract a single-value flag (`--name value`) from an argv tail. Returns the
 * value, the surviving args, and whether the flag was malformed (present with no
 * value — the next token is another flag or the flag was last). A malformed flag
 * is a hard error so the CLI never silently substitutes a default.
 */
function takeFlag(
  args: readonly string[],
  name: string,
): { value?: string; rest: string[]; malformed: boolean } {
  const index = args.indexOf(name);
  if (index < 0) return { rest: [...args], malformed: false };
  const next = args[index + 1];
  if (next === undefined || next.startsWith("--")) {
    return { rest: [...args], malformed: true };
  }
  const rest = args.filter((_, i) => i !== index && i !== index + 1);
  return { value: next, rest, malformed: false };
}

/** Split `id@version` into its parts. Returns undefined when `@version` is absent. */
function parsePackRef(ref: string | undefined): { id: string; version: string } | undefined {
  if (!ref) return undefined;
  const at = ref.lastIndexOf("@");
  if (at <= 0 || at === ref.length - 1) return undefined;
  return { id: ref.slice(0, at), version: ref.slice(at + 1) };
}

function runList(rest: readonly string[], write: LineWriter): number {
  const json = rest.includes("--json");
  const store = takeFlag(rest, "--store");
  if (store.malformed) {
    write(LIST_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const packs = listInstalledPacks(store.value ?? DEFAULT_STORE_DIR);
  if (json) {
    write(JSON.stringify(packs, null, 2));
  } else {
    renderList(packs, write);
  }
  return EXIT_OK;
}

function runInspect(rest: readonly string[], write: LineWriter): number {
  const json = rest.includes("--json");
  const store = takeFlag(rest, "--store");
  if (store.malformed) {
    write(INSPECT_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const positional = store.rest.filter((arg) => !arg.startsWith("--"));
  const ref = parsePackRef(positional[0]);
  if (!ref) {
    write(INSPECT_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const inspection = inspectPack(store.value ?? DEFAULT_STORE_DIR, ref.id, ref.version);
  if (!inspection) {
    write(`Pack '${ref.id}@${ref.version}' is not installed.`);
    return EXIT_VALIDATION_FAILURE;
  }
  if (json) {
    write(JSON.stringify(inspection, null, 2));
  } else {
    renderInspection(inspection, write);
  }
  return EXIT_OK;
}

function runRemove(rest: readonly string[], write: LineWriter): number {
  const store = takeFlag(rest, "--store");
  if (store.malformed) {
    write(REMOVE_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const pins = takeFlag(store.rest, "--pins");
  if (pins.malformed) {
    write(REMOVE_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const ref = parsePackRef(pins.rest.filter((arg) => !arg.startsWith("--"))[0]);
  if (!ref) {
    write(REMOVE_USAGE);
    return EXIT_TOOL_FAILURE;
  }

  let isPinned: PinPredicate;
  try {
    isPinned = pinPredicateFromFile(pins.value);
  } catch {
    // A missing or malformed --pins file is a tool failure, not a validation
    // failure — surface it as exit 2 instead of letting the throw escape.
    write(REMOVE_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const result = removePack(store.value ?? DEFAULT_STORE_DIR, ref.id, ref.version, isPinned);
  if (!result.ok) {
    write(result.message);
    return EXIT_VALIDATION_FAILURE;
  }
  write(`Removed ${result.removed.packId}@${result.removed.version}.`);
  return EXIT_OK;
}

/**
 * `pack activate <id@version> --tenant <t> [--store <dir>]`: activate an installed
 * immutable revision for ONE tenant. Refuses (exit 1) when the revision is not
 * installed, the digest mismatches, or activating it would duplicate a problem id
 * / require an unavailable runtime — the duplicate-id check runs BEFORE the record
 * is written. Bad usage (missing ref / `--tenant`) is a tool failure (exit 2).
 */
function runActivate(rest: readonly string[], write: LineWriter): number {
  const parsed = parseActivationArgs(rest);
  if (!parsed) {
    write(ACTIVATE_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const store = new ActivationStore(parsed.store);
  const result = store.activate({
    tenantId: parsed.tenant,
    packId: parsed.ref.id,
    version: parsed.ref.version,
  });
  if (!result.ok) {
    write(result.message);
    return EXIT_VALIDATION_FAILURE;
  }
  const verb = result.alreadyActive ? "already active" : "activated";
  write(
    `Pack ${verb} for tenant '${parsed.tenant}': ${result.record.packId}@${result.record.version}`,
  );
  return EXIT_OK;
}

/**
 * `pack deactivate <id@version> --tenant <t> [--store <dir>]`: deactivate ONE
 * tenant's active revision. Refuses (exit 1) when it was not active for the
 * tenant; an event already pinned to that revision is untouched (its catalog is
 * immutable). Bad usage is a tool failure (exit 2).
 */
function runDeactivate(rest: readonly string[], write: LineWriter): number {
  const parsed = parseActivationArgs(rest);
  if (!parsed) {
    write(DEACTIVATE_USAGE);
    return EXIT_TOOL_FAILURE;
  }
  const store = new ActivationStore(parsed.store);
  const result = store.deactivate({
    tenantId: parsed.tenant,
    packId: parsed.ref.id,
    version: parsed.ref.version,
  });
  if (!result.ok) {
    write(result.message);
    return EXIT_VALIDATION_FAILURE;
  }
  write(
    `Pack deactivated for tenant '${parsed.tenant}': ${result.record.packId}@${result.record.version}`,
  );
  return EXIT_OK;
}

/**
 * Parse the shared `<id@version> --tenant <t> [--store <dir>]` argv tail for the
 * activate / deactivate subcommands. Returns undefined on any malformed flag,
 * missing tenant, or missing `id@version` so the caller surfaces a tool failure.
 */
function parseActivationArgs(
  rest: readonly string[],
): { ref: { id: string; version: string }; tenant: string; store: string } | undefined {
  const store = takeFlag(rest, "--store");
  if (store.malformed) return undefined;
  const tenant = takeFlag(store.rest, "--tenant");
  if (tenant.malformed || !tenant.value) return undefined;
  const ref = parsePackRef(tenant.rest.filter((arg) => !arg.startsWith("--"))[0]);
  if (!ref) return undefined;
  return { ref, tenant: tenant.value, store: store.value ?? DEFAULT_STORE_DIR };
}

/**
 * Build a pin predicate from an optional pins file. The file is a JSON array of
 * `{ packId, version }` records modelling event / deployment / activation
 * references; a revision listed there is pinned. With no file, nothing is pinned.
 */
function pinPredicateFromFile(pinsPath: string | undefined): PinPredicate {
  if (!pinsPath) return () => false;
  const pins = readPinRecords(pinsPath);
  return (entry: PackLockEntry) =>
    pins.some((pin) => pin.packId === entry.packId && pin.version === entry.version);
}

/** Parse the pins file into `{ packId, version }` records. Validated with Zod. */
function readPinRecords(pinsPath: string): readonly { packId: string; version: string }[] {
  const raw = fs.readFileSync(pinsPath, "utf-8");
  const parsed = PinRecordsSchema.parse(JSON.parse(raw));
  return parsed;
}

function renderList(packs: readonly InstalledPackSummary[], write: LineWriter): void {
  if (packs.length === 0) {
    write("No packs installed.");
    return;
  }
  write(`Installed packs: ${packs.length}`);
  for (const pack of packs) {
    write(
      `  - ${pack.packId}@${pack.version} (${pack.sourceKind}, ${pack.problemCount} problem${
        pack.problemCount === 1 ? "" : "s"
      }, ${pack.contentDigest})`,
    );
  }
}

function renderInspection(inspection: PackInspection, write: LineWriter): void {
  write(`${inspection.packId}@${inspection.version}`);
  write(`  source: ${inspection.sourceKind}`);
  write(`  digest: ${inspection.contentDigest}`);
  write(`  core: ${inspection.core}`);
  write(
    `  runtimes: ${inspection.requiredRuntimes.map((r) => `${r.provider}/${r.engine}`).join(", ")}`,
  );
  write(`  problems: ${inspection.problemIds.join(", ")}`);
  if (inspection.dependencies.length > 0) {
    write("  dependencies:");
    for (const dependency of inspection.dependencies) {
      write(
        `    - ${dependency.id} ${dependency.range} (${
          dependency.satisfied ? "satisfied" : "unmet"
        })`,
      );
    }
  }
}
