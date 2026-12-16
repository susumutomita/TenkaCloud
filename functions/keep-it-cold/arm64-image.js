import { createVerifiedArm64Disk } from "../../examples/keep-it-cold/practice/arm64-disk.mjs";
import { serveArm64Disk } from "../../examples/keep-it-cold/practice/arm64-disk-response.mjs";

const diskPath = "/keep-it-cold/arm64-image";
const manifestPath = "/keep-it-cold/arm64-disk-manifest.json";
const logicalOrigin = "https://practice-assets.invalid";
const manifestLimit = 24 * 1024;

async function loadManifest(response) {
  if (
    !response.ok ||
    !response.body ||
    !response.headers.get("Content-Type")?.toLowerCase().startsWith("application/json")
  )
    return null;
  const stream = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "",
    length = 0;
  try {
    for (;;) {
      const { value, done } = await stream.read();
      if (done) break;
      length += value.byteLength;
      if (length > manifestLimit) throw new Error("ARM64 manifest exceeds the size limit");
      buffer += decoder.decode(value, { stream: true });
    }
    return JSON.parse(buffer + decoder.decode());
  } finally {
    await stream.cancel();
    stream.releaseLock();
  }
}

// This route serves one public, immutable Linux image composed from deployed
// static files. No cookies, credentials, or user-selected destinations are forwarded.
export async function onRequest({ request, env }) {
  const route = new URL(request.url);
  if (route.pathname !== diskPath) return new Response(null, { status: 404 });
  // unkernel adds a cache discriminator to block reads. It may select only
  // this same image and is never forwarded to the Pages asset binding.
  if (
    route.search &&
    (request.method !== "GET" ||
      !request.headers.has("Range") ||
      !/^\?kwb=[A-Za-z0-9_.%-]{1,128}$/.test(route.search))
  )
    return new Response(null, { status: 404 });
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response(null, { status: 405, headers: { Allow: "GET, HEAD" } });
  }
  try {
    // Older workerd versions reject Request.redirect="error". A manual
    // redirect stays inside this function and is rejected by the manifest/part readers.
    const fetchAsset = (url, init) =>
      env.ASSETS.fetch(
        new Request(new URL(url.pathname, route.origin), {
          ...init,
          redirect: "manual",
        }),
      );
    const data = await loadManifest(await fetchAsset(new URL(manifestPath, logicalOrigin)));
    if (data === null) return new Response(null, { status: 404 });
    const disk = createVerifiedArm64Disk(data, logicalOrigin, {
      fetchAsset,
      signal: request.signal,
    });
    return serveArm64Disk(request, disk);
  } catch {
    return new Response(null, { status: 503 });
  }
}
