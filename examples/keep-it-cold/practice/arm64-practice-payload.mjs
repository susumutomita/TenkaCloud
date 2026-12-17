const MiB = 1024 * 1024;
// ARM64 format 1 carried the Amazon installer. Format 2 uses the pinned guest disk for the CLI.
export const arm64PayloadFormat = 2;
export const arm64PayloadPartBytes = 4 * MiB;
export const arm64PayloadFileLimits = Object.freeze({
  simulator: 128 * MiB,
  "guest-seed": 16 * MiB,
  "console-op": 16 * MiB,
  "starter-controller.py": 32 * 1024,
  "zip-arm64": 2 * MiB,
  "arm64-provision-repair-profile.sh": 16 * 1024,
  "arm64-practice-aws-config": 4 * 1024,
});
const hashPattern = /^[a-f0-9]{64}$/;
const hashOf = async (data) => Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", data)),
  (byte) => byte.toString(16).padStart(2, "0")).join("");

async function fetchFixed(url, size, hash, fetchAsset, signal) {
  signal?.throwIfAborted();
  const response = await fetchAsset(url, { signal, redirect: "error", credentials: "omit" });
  if (response.status !== 200 || !response.body || response.redirected) {
    await response.body?.cancel();
    throw new Error("Required ARM64 practice asset is unavailable");
  }
  const reader = response.body.getReader();
  const bytes = new Uint8Array(size);
  let read = 0;
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      if (value.byteLength > size - read) throw new Error("ARM64 practice asset exceeded its declared size");
      bytes.set(value, read);
      read += value.byteLength;
    }
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
  signal?.throwIfAborted();
  if (read !== size || await hashOf(bytes) !== hash) throw new Error("ARM64 practice asset integrity check failed");
  signal?.throwIfAborted();
  return bytes;
}

// The launcher gets its manifest digest and length from the release selector,
// not an unrelated response header or query parameter.
export async function loadArm64PracticePayload(manifestURL, expected, {
  fetchAsset = fetch, signal,
} = {}) {
  const url = new URL(manifestURL, location.href);
  if (url.protocol !== "https:" || url.origin !== location.origin || url.username ||
      url.password || url.search || url.hash || !url.pathname.endsWith("/arm64-assets.json")) {
    throw new Error("ARM64 practice assets must use the pinned same-origin release path");
  }
  if (!expected || !Number.isSafeInteger(expected.bytes) || expected.bytes < 1 || expected.bytes > 32 * 1024 ||
    !hashPattern.test(expected.sha256 ?? "")) throw new Error("Missing ARM64 practice manifest pin");
  const json = await fetchFixed(url, expected.bytes, expected.sha256, fetchAsset, signal);
  const manifest = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(json));
  if (manifest?.format !== arm64PayloadFormat || !manifest.files || Array.isArray(manifest.files) ||
    Object.keys(manifest.files).length !== Object.keys(arm64PayloadFileLimits).length) {
    throw new Error("Invalid ARM64 practice manifest");
  }
  for (const [name, limit] of Object.entries(arm64PayloadFileLimits)) {
    const item = manifest.files[name];
    if (!item || !Number.isSafeInteger(item.bytes) || item.bytes < 1 || item.bytes > limit ||
      !hashPattern.test(item.sha256 ?? "") || !Array.isArray(item.parts) ||
      item.parts.length !== Math.ceil(item.bytes / arm64PayloadPartBytes) ||
      item.parts.some(hash => typeof hash !== "string" || !hashPattern.test(hash))) {
      throw new Error("Invalid ARM64 practice asset descriptor: " + name);
    }
  }
  const files = {};
  for (const name of Object.keys(arm64PayloadFileLimits)) {
    const { bytes, sha256, parts } = manifest.files[name];
    const output = new Uint8Array(bytes);
    for (const [index, hash] of parts.entries()) {
      const start = index * arm64PayloadPartBytes;
      const chunk = await fetchFixed(new URL("parts/" + hash + ".bin", url),
        Math.min(arm64PayloadPartBytes, bytes - start), hash, fetchAsset, signal);
      output.set(chunk, start);
    }
    if (await hashOf(output) !== sha256) throw new Error("ARM64 practice payload integrity check failed: " + name);
    signal?.throwIfAborted();
    files[name] = output;
  }
  return files;
}
