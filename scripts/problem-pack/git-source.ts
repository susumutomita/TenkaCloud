/**
 * The checked form of a Git source. Every rule here runs BEFORE any fetch: an immutable, full
 * 40-hex commit over HTTPS, without credentials in the URL, and with a subdirectory that stays
 * inside of the repository. The transport is {@link GitArchiveFetcher}, so callers are testable
 * offline.
 */

import * as path from "node:path";
import { z } from "zod";

/** A full, immutable Git commit: exactly 40 lowercase or uppercase hex chars. */
const FULL_COMMIT_PATTERN = /^[0-9a-fA-F]{40}$/;

/**
 * The validated, normalized Git source. `subdir` is a POSIX relative path or the
 * empty string for the repository root. This is the only shape the acquisition
 * trusts — it is produced exclusively by {@link parseGitSource}.
 */
export interface GitSource {
  /** The HTTPS repository URL (credentials already proven absent). */
  readonly repositoryUrl: string;
  /** The resolved immutable commit (full 40-hex SHA-1). */
  readonly commit: string;
  /** Subdir within the repository holding the pack root (POSIX, "" for root). */
  readonly subdir: string;
}

/** Discriminated result of {@link parseGitSource}. Never throws on bad input. */
export type ParseGitSourceResult =
  | { readonly ok: true; readonly source: GitSource }
  | { readonly ok: false; readonly message: string };

/**
 * Zod schema for the raw `(url, commit, subdir)` boundary. It enforces the
 * immutability + HTTPS + no-credentials rules at the type boundary so malformed
 * input fails loudly rather than reaching the fetcher. Path-safety of `subdir` is
 * checked separately (it needs filesystem-relative reasoning, not just a regex).
 */
const GitSourceInputSchema = z
  .object({
    url: z
      .string()
      .min(1)
      .refine((value) => isHttpsUrl(value), {
        message:
          "Repository URL must be HTTPS (https://...). ssh://, git://, http://, file://, and scp-style git@host:path are not supported.",
      })
      .refine((value) => !hasEmbeddedCredentials(value), {
        message:
          "Repository URL must not embed credentials. Remove the 'user:pass@' / 'token@' userinfo from the URL.",
      })
      .refine((value) => !hasQueryOrFragment(value), {
        message:
          "Repository URL must not contain a query string or fragment (e.g. '?token=...' / '#frag'). Pass a clean https://host/path repository URL.",
      }),
    commit: z.string().regex(FULL_COMMIT_PATTERN, {
      message:
        "--commit must be an immutable full 40-character commit hash. Branch names, tags, HEAD, floating refs, and abbreviated hashes are rejected.",
    }),
    subdir: z.string().optional(),
  })
  .strict();

/** The raw, untrusted input accepted by {@link parseGitSource}. */
export interface GitSourceInput {
  readonly url: string;
  readonly commit: string;
  readonly subdir?: string;
}

/**
 * Validate + normalize a raw Git source spec. Returns a refusal (never throws)
 * for a non-HTTPS scheme, embedded credentials, a non-immutable / abbreviated
 * commit, or a subdir that escapes the repository root. The returned
 * {@link GitSource} is the only thing that is fetched.
 */
export function parseGitSource(input: GitSourceInput): ParseGitSourceResult {
  const parsed = GitSourceInputSchema.safeParse(input);
  if (!parsed.success) {
    return { ok: false, message: parsed.error.issues.map((issue) => issue.message).join("; ") };
  }
  const subdir = normalizeSubdir(parsed.data.subdir);
  if (subdir === undefined) {
    return {
      ok: false,
      message:
        "--subdir must be a relative path inside the repository (no '..', absolute paths, or leading slash).",
    };
  }
  return {
    ok: true,
    source: {
      repositoryUrl: parsed.data.url,
      commit: parsed.data.commit.toLowerCase(),
      subdir,
    },
  };
}

/** True only for a well-formed `https://` URL (rejects every other scheme). */
function isHttpsUrl(value: string): boolean {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return false;
  }
  return url.protocol === "https:";
}

/** True when the URL carries any userinfo (`user:pass@` or `token@`). */
function hasEmbeddedCredentials(value: string): boolean {
  try {
    const url = new URL(value);
    return url.username.length > 0 || url.password.length > 0;
  } catch {
    // A URL we cannot parse is rejected by the HTTPS check anyway; treat the
    // credential check as "no opinion" here so the HTTPS message wins.
    return false;
  }
}

/**
 * True when the URL carries a query string or fragment. A `?token=...` query is
 * another way to smuggle a credential into a repository URL, and a fragment has
 * no meaning for a Git remote — both are rejected so the source ref stays a clean
 * `https://host/path` URL.
 */
function hasQueryOrFragment(value: string): boolean {
  try {
    const url = new URL(value);
    return url.search.length > 0 || url.hash.length > 0;
  } catch {
    // Unparseable URLs are caught by the HTTPS check; no opinion here.
    return false;
  }
}

/**
 * Normalize an optional subdir to a POSIX relative path strictly inside the
 * repository root. Returns "" for the root (absent / "." / empty) and undefined
 * when the value escapes via `..`, is absolute, or is otherwise unsafe.
 */
function normalizeSubdir(subdir: string | undefined): string | undefined {
  if (subdir === undefined || subdir === "" || subdir === ".") return "";
  if (path.isAbsolute(subdir)) return undefined;
  const segments = subdir.split(/[\\/]/);
  if (segments.some((segment) => segment === "..")) return undefined;
  // Collapse "." segments and rejoin as POSIX. Reject if nothing remains.
  const clean = segments.filter((segment) => segment.length > 0 && segment !== ".");
  if (clean.length === 0) return "";
  // A normalized path that climbs out (defense in depth) is rejected.
  const joined = clean.join("/");
  if (joined.startsWith("/") || joined.includes("..")) return undefined;
  return joined;
}

/**
 * The transport boundary. A fetcher materializes the pack root for a pinned Git
 * revision into `request.destinationDir` (a fresh empty temporary directory the
 * caller created). After it returns, `destinationDir` must contain the pack as if
 * it were a local pack directory (i.e. `tenkacloud-pack.json` at its top level
 * when no subdir, or the subdir contents promoted to the top level when a subdir
 * is given). It must NOT run Git hooks or any package-manager lifecycle script.
 *
 * Injected so unit tests run offline; {@link realGitArchiveFetcher} is the default.
 */
export type GitArchiveFetcher = (request: GitArchiveRequest) => void;

/** The fetch request handed to a {@link GitArchiveFetcher}. */
export interface GitArchiveRequest {
  /** Validated HTTPS repository URL. */
  readonly repositoryUrl: string;
  /** Resolved immutable full 40-hex commit. */
  readonly commit: string;
  /** Subdir within the repository ("" for the root). */
  readonly subdir: string;
  /** Empty temporary directory the fetcher must materialize the pack root into. */
  readonly destinationDir: string;
  /** Full catalog snapshots reject links rather than silently excluding them. */
  readonly rejectLinks?: boolean;
}
