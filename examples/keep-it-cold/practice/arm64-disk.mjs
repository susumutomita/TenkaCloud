// Reads an immutable, split Linux disk from same-origin static assets.
// This does not require the web host to honor HTTP Range on static files.
const partBytes = 4 * 1024 * 1024;
const imageLimit = 1024 * 1024 * 1024;
const digestPattern = /^[a-f0-9]{64}$/;

function checkManifest(manifest) {
  const { byteLength, hashes } = manifest;
  if (!Number.isSafeInteger(byteLength) || byteLength < 1 || byteLength > imageLimit ||
      !Array.isArray(hashes) || hashes.length !== Math.ceil(byteLength / partBytes) ||
      !Array.from(hashes).every((hash) => typeof hash === "string" && digestPattern.test(hash))) {
    throw new TypeError("Invalid ARM64 disk manifest");
  }
}

async function readBounded(response, expectedLength) {
  if (!response.ok || !response.body) throw new Error("ARM64 disk part is unavailable");
  const reader = response.body.getReader();
  const buffer = new Uint8Array(expectedLength);
  let offset = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value.byteLength > buffer.length - offset) throw new Error("Oversize ARM64 disk part");
      buffer.set(value, offset);
      offset += value.byteLength;
    }
    if (offset !== buffer.length) throw new Error("Truncated ARM64 disk part");
    return buffer;
  } finally {
    await reader.cancel();
    reader.releaseLock();
  }
}

async function hexDigest(bytes) {
  const binary = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(binary), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

// The caller passes a build-pinned manifest, not one fetched from a user-selected URL.
// Read results are copied; writes, reusing a corrupt part, and fetching another origin are impossible.
export function createVerifiedArm64Disk(manifest, origin, { fetchAsset = fetch, signal } = {}) {
  checkManifest(manifest);
  const base = new URL(origin);
  if (base.protocol !== "https:" || base.origin !== origin) throw new TypeError("Expected a fixed HTTPS asset origin");
  const size = manifest.byteLength;
  const hashes = [...manifest.hashes];
  const cache = new Map();
  async function load(index) {
    signal?.throwIfAborted();
    const path = "/keep-it-cold/arm64-parts/" + hashes[index] + ".part";
    const response = await fetchAsset(new URL(path, base), {
      credentials: "omit", redirect: "error", signal,
    });
    const bytes = await readBounded(response, Math.min(partBytes, size - index * partBytes));
    if (await hexDigest(bytes) !== hashes[index]) throw new Error("ARM64 disk part failed integrity");
    signal?.throwIfAborted();
    return bytes;
  }
  function part(index) {
    const previous = cache.get(index);
    if (previous) {
      cache.delete(index);
      cache.set(index, previous);
      return previous;
    }
    const next = load(index);
    cache.set(index, next);
    if (cache.size > 4) cache.delete(cache.keys().next().value);
    next.catch(() => {
      if (cache.get(index) === next) cache.delete(index);
    });
    return next;
  }
  async function read(offset, length) {
    signal?.throwIfAborted();
    if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) ||
      offset < 0 || length < 0 || offset > size || length > size - offset || length > partBytes) {
      throw new RangeError("ARM64 disk read is outside the bounded image");
    }
    const bytes = new Uint8Array(length);
    for (let copied = 0; copied < length;) {
      const position = offset + copied;
      const start = position % partBytes;
      const source = await part(Math.floor(position / partBytes));
      const n = Math.min(length - copied, source.length - start);
      bytes.set(source.subarray(start, start + n), copied);
      copied += n;
    }
    return bytes;
  }
  return { size, read };
}
