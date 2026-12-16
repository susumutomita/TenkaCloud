const transferChunk = 4 * 1024 * 1024;

function bounds(range, size) {
  if (range === null) return { start: 0, end: size - 1, status: 200 };
  const pairs = /^bytes=(\d+)-(\d*)$/.exec(range);
  if (!pairs) return null;
  const start = Number(pairs[1]);
  const last = pairs[2] ? Number(pairs[2]) : size - 1;
  if (!Number.isSafeInteger(start) || !Number.isSafeInteger(last) || start >= size || start > last) return null;
  return { start, end: Math.min(last, size - 1), status: 206 };
}

function chunks(disk, offset, end, signal) {
  let start = offset;
  return new ReadableStream({
    async pull(controller) {
      signal.throwIfAborted();
      if (start > end) {
        controller.close();
        return;
      }
      const size = Math.min(transferChunk, end - start + 1);
      const part = await disk.read(start, size);
      if (part.byteLength !== size) throw new Error("Verified disk returned the wrong length");
      signal.throwIfAborted();
      controller.enqueue(part);
      start += part.byteLength;
    },
  });
}

// Mount at one versioned disk path, not as a general proxy. The supplied disk is
// immutable and verifies each static part before allowing its bytes to be served.
export function serveArm64Disk(request, disk) {
  const headers = new Headers({
    "Accept-Ranges": "bytes",
    "Content-Type": "application/octet-stream",
    "Cross-Origin-Resource-Policy": "same-origin",
    "X-Content-Type-Options": "nosniff",
  });
  if (request.method === "HEAD") {
    headers.set("Content-Length", String(disk.size));
    return new Response(null, { headers });
  }
  if (request.method !== "GET") {
    headers.set("Allow", "GET, HEAD");
    return new Response(null, { status: 405, headers });
  }
  const slice = bounds(request.headers.get("range"), disk.size);
  if (!slice) {
    headers.set("Content-Range", `bytes */${disk.size}`);
    return new Response(null, { status: 416, headers });
  }
  const { start, end, status } = slice;
  headers.set("Content-Length", String(end - start + 1));
  if (status === 206) headers.set("Content-Range", `bytes ${start}-${end}/${disk.size}`);
  return new Response(chunks(disk, start, end, request.signal), { status, headers });
}
