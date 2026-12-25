/**
 * The tables of the reference pages in `docs/site/reference`, from the sources that they describe:
 * the pack manifest and problem metadata of `packages/problem-sdk`, the usage that
 * `rust/crates/cli/src/pack.rs` prints and the codes of the validator in `rust/crates/catalog`.
 *
 *     bun run generate:reference
 *
 * writes `docs/site/reference.json`. A test fails while the file does not match its sources.
 */

import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { DEFAULT_ENTRY } from "../../packages/problem-runtime/src/index";
import { PACK_SCHEMA_VERSION } from "../../packages/problem-sdk/src/index";
import { PACK_PROVIDERS } from "../../packages/problem-sdk/src/internal";

const REPO_ROOT = resolve(import.meta.dirname, "../..");
export const OUTPUT_PATH = resolve(REPO_ROOT, "docs/site/reference.json");
const PACK_CLI_PATH = resolve(REPO_ROOT, "rust/crates/cli/src/pack.rs");
const PACK_VALIDATOR_PATH = resolve(REPO_ROOT, "rust/crates/catalog/src/pack/mod.rs");

interface ManifestFieldReference {
  readonly name: string;
  readonly type: string;
  readonly required: boolean;
  readonly constraint: string;
}

interface MetadataFieldReference {
  readonly name: string;
  readonly type: string;
  readonly required: boolean;
  readonly description: string;
}

interface CliCommandReference {
  readonly name: string;
  readonly usage: string;
}

interface ValidationErrorReference {
  readonly code: string;
  readonly explanation: string;
}

interface ProvenanceFactReference {
  readonly title: string;
  readonly detail: string;
  readonly maturity: "stable" | "preview" | "planned";
}

// --- Pack manifest reference --------------------------------------------------

// Field facts are derived from `PackManifestSchema` in problem-sdk/manifest.ts.
// Each row mirrors a `.strict()` schema key; the `required` flag tracks whether
// the schema marks it `.optional()`. The constraints are paraphrased from the
// schema's regex / refine messages (a human gloss, not a second source of truth).
const MANIFEST_FIELDS: readonly ManifestFieldReference[] = [
  {
    name: "schemaVersion",
    type: `${PACK_SCHEMA_VERSION} (literal)`,
    required: true,
    constraint: `Must equal the current pack schema version (${PACK_SCHEMA_VERSION}).`,
  },
  {
    name: "id",
    type: "string",
    required: true,
    constraint: "Reverse-DNS style, lowercase, two or more dot-separated segments.",
  },
  {
    name: "version",
    type: "string",
    required: true,
    constraint: "Exact SemVer (major.minor.patch with optional pre-release / build).",
  },
  {
    name: "core",
    type: "string",
    required: true,
    constraint: "SemVer range the pack requires of the platform core.",
  },
  { name: "title", type: "string", required: true, constraint: "Non-empty display title." },
  {
    name: "description",
    type: "string",
    required: true,
    constraint: "Non-empty pack description.",
  },
  { name: "license", type: "string", required: true, constraint: "Non-empty license identifier." },
  {
    name: "problemsRoot",
    type: "string",
    required: true,
    constraint: "Relative path without '..' traversal; not an absolute root.",
  },
  {
    name: "requiredRuntimes",
    type: "ProviderEngine[]",
    required: true,
    constraint: `Each entry is { provider, engine }; provider ∈ { ${PACK_PROVIDERS.join(", ")} }.`,
  },
  {
    name: "dependencies",
    type: "Dependency[]",
    required: false,
    constraint: "Optional. Each { id (reverse-DNS), range (SemVer range) }; ids must be unique.",
  },
];

// --- Problem metadata reference -----------------------------------------------

// Derived from the `ProblemMetadata` interface and `validateProblemMetadata` in
// problem-sdk/problem-metadata.ts. The SDK owns id / runtime / scoring and is
// forward-compatible with extra catalog-display fields it does not interpret.
const METADATA_FIELDS: readonly MetadataFieldReference[] = [
  {
    name: "id",
    type: "string",
    required: true,
    description: "Stable, non-empty problem identifier. Validated by the SDK.",
  },
  {
    name: "runtime",
    type: "object | composite",
    required: false,
    description:
      "Runtime descriptor ({ provider, engine, entry }) or a composite { kind: 'composite', targets }. Defaults to aws/cloudformation when absent.",
  },
  {
    name: "cfnTemplate",
    type: "string",
    required: false,
    description: `Legacy single deploy-body filename. Defaults to '${DEFAULT_ENTRY}' when neither runtime.entry nor cfnTemplate is set.`,
  },
  {
    name: "scoring",
    type: "ProblemScoringMetadata",
    required: false,
    description:
      "One of the six built-in scoring kinds (flag, multi-flag, uptime-flat, uptime-multi, phased-polling, attack-detection) plus composite-probe.",
  },
  {
    name: "endpoints",
    type: "unknown",
    required: false,
    description: "Optional endpoint declarations validated by the metadata-section validators.",
  },
  {
    name: "phases",
    type: "unknown",
    required: false,
    description: "Optional phase declarations for phased-polling problems.",
  },
  {
    name: "disruptions",
    type: "unknown",
    required: false,
    description: "Optional disruption declarations for resilience problems.",
  },
];

// --- CLI reference ------------------------------------------------------------

// Parsed from the usage that the command itself prints, so a renamed command or a
// changed option changes the regenerated output (or fails the drift check).
const CLI_USAGE_PATTERN = /tenkacloud pack ([a-z-]+) ([^"\\\n]*)/g;

function buildCliReference(): readonly CliCommandReference[] {
  const source = readFileSync(PACK_CLI_PATH, "utf8");
  const usage = /const USAGE: &str = "[\s\S]*?";/.exec(source)?.[0] ?? "";
  const commands = [...usage.matchAll(CLI_USAGE_PATTERN)].map(([, name = "", options = ""]) => ({
    name,
    usage: `tenkacloud pack ${name} ${options}`.trim(),
  }));
  if (commands.length === 0) {
    throw new Error(`No usage was found in ${PACK_CLI_PATH}; the CLI contract changed.`);
  }
  return commands.sort((a, b) => a.name.localeCompare(b.name));
}

// --- Validation error reference -----------------------------------------------

// Every code of the validator gets a user-facing explanation. The codes are parsed from
// the validator, so adding or removing one forces this list (and the docs) to change.
const VALIDATION_CODE_PATTERN = /"((?:PACK|PROBLEM|RUNTIME)_[A-Z_]+)"/g;

const VALIDATION_CODE_EXPLANATIONS: Readonly<Record<string, string>> = {
  PACK_DIR_MISSING: "The pack directory does not exist. Check the path passed to the validator.",
  PACK_MANIFEST_MISSING: "No tenkacloud-pack.json was found at the pack root.",
  PACK_MANIFEST_UNREADABLE: "tenkacloud-pack.json exists but could not be read.",
  PACK_MANIFEST_INVALID:
    "tenkacloud-pack.json is not valid JSON, or a field breaks the contract. The path names the field.",
  PACK_PROBLEMS_ROOT_MISSING: "The directory named by problemsRoot does not exist inside the pack.",
  PACK_PROBLEMS_ROOT_TRAVERSAL:
    "problemsRoot escapes the pack root (absolute path or '..' traversal).",
  PACK_DUPLICATE_PROBLEM_ID: "Two problems in the pack declare the same id; ids must be unique.",
  PACK_ARTIFACT_TRAVERSAL: "A problem references a deploy artifact outside of the pack.",
  PACK_ARTIFACT_MISSING: "A problem declares an artifact (template / entry) that does not exist.",
  PROBLEM_METADATA_INVALID:
    "A problem's metadata.json is not a valid object or a required field is missing / malformed.",
  RUNTIME_MISMATCH:
    "A problem uses a runtime (provider/engine) that the manifest's requiredRuntimes does not list.",
};

function buildValidationErrors(): readonly ValidationErrorReference[] {
  const source = readFileSync(PACK_VALIDATOR_PATH, "utf8");
  const found = [...source.matchAll(VALIDATION_CODE_PATTERN)].map(([, code = ""]) => code);
  const codes = [...new Set(found)];
  if (codes.length === 0) {
    throw new Error(`No codes were found in ${PACK_VALIDATOR_PATH}; the validator changed.`);
  }
  const errors: ValidationErrorReference[] = codes.map((code) => {
    const explanation = VALIDATION_CODE_EXPLANATIONS[code];
    if (!explanation) {
      throw new Error(
        `Validator code '${code}' has no user-facing explanation. Add it to VALIDATION_CODE_EXPLANATIONS.`,
      );
    }
    return { code, explanation };
  });
  return errors.sort((a, b) => a.code.localeCompare(b.code));
}

// --- Security and provenance reference ----------------------------------------

// Provenance facts are derived from the manifest's inert-by-design guarantees and
// snapshot.ts (immutable snapshots, content digest, pinned Git commit provenance).
const PROVENANCE_FACTS: readonly ProvenanceFactReference[] = [
  {
    title: "Inert manifest (no executable hooks)",
    detail:
      "v1 manifests carry no author credentials, remote URLs, scripts, or executable hooks. The schema is .strict(), so every unknown top-level field is rejected.",
    maturity: "stable",
  },
  {
    title: "Immutable content-addressed snapshots",
    detail:
      "Installing a pack hashes a canonical, sorted file list and the bytes of each file into a SHA-256 content digest. Re-installing the same id+version with a different digest fails closed.",
    maturity: "stable",
  },
  {
    title: "Pinned Git provenance",
    detail:
      "A git-sourced pack records the HTTPS repository URL (credentials stripped), the resolved immutable 40-hex commit, and the subdir. Fetch is shallow, hooks-disabled, and resolves only the pinned commit — never a floating ref.",
    maturity: "stable",
  },
  {
    title: "No remote / mutable sources",
    detail:
      "The only source kinds are 'local' (a directory) and 'git' (a pinned commit). There is no mutable / floating reference path and no runtime code execution during install.",
    maturity: "stable",
  },
];

/** The whole file, as Biome formats it: two spaces and one key per line. */
export function generateReference(): string {
  const reference = {
    manifestFields: MANIFEST_FIELDS,
    metadataFields: METADATA_FIELDS,
    cliCommands: buildCliReference(),
    validationErrors: buildValidationErrors(),
    provenanceFacts: PROVENANCE_FACTS,
  };
  return `${JSON.stringify(reference, null, 2)}\n`;
}

if (import.meta.main) writeFileSync(OUTPUT_PATH, generateReference());
