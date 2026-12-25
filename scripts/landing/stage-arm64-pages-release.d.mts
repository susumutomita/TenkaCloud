import type { Buffer } from "node:buffer";

interface Arm64PagesRelease {
  path: string;
  entries: [name: string, sha256: string][];
  reader: { get(name: string): Buffer | undefined };
  sources: {
    archiveSha256: string;
    parts: { file: string; sha256: string }[];
  };
}

export const requiredArm64PagesFiles: readonly string[];
export function createArm64PagesManifest(input: string): { sha256: string; files: number };
export function readArm64PagesRelease(input: string, pin: string): Arm64PagesRelease;
export function licenseLinks(base: string, names: string[]): string;
export function stageArm64PagesRelease(
  destination: string,
  release: Arm64PagesRelease,
): { practiceHref: string; practiceEntry: "arm64-practice.mjs" };
export function addArm64IsolationHeaders(existing?: string): string;
