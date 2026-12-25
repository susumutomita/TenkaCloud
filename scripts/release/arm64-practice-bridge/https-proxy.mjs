import assert from "node:assert/strict";
import { request } from "node:http";
import { createServer } from "node:https";
import { readFileSync } from "node:fs";

export function proxyOptions(req, port) {
  if (
    !["GET", "HEAD"].includes(req.method) ||
    typeof req.url !== "string" ||
    !req.url.startsWith("/keep-it-cold/") ||
    req.url.length > 2048
  ) return null;
  const url = new URL(req.url, "http://127.0.0.1");
  if (url.hostname !== "127.0.0.1" || !url.pathname.startsWith("/keep-it-cold/")) return null;
  // The route only needs same-origin public asset headers. Never relay
  // authorization, cookies, proxy hints, user-supplied hosts or referers.
  const headers = { host: "127.0.0.1:" + port };
  for (const name of ["range", "if-range", "if-none-match", "if-modified-since", "accept"]) {
    if (typeof req.headers[name] === "string") headers[name] = req.headers[name];
  }
  return { hostname: "127.0.0.1", port, path: url.pathname + url.search, method: req.method, headers };
}

// Pages sends a .html request to its extensionless URL. Pass that on as the live
// site does, but let no answer lead the browser out of the exercise.
export function relayable({ statusCode, headers }) {
  if (statusCode < 300 || statusCode >= 400 || statusCode === 304) return true;
  const { location } = headers;
  return typeof location === "string" && location.startsWith("/keep-it-cold/") &&
    new URL(location, "http://127.0.0.1").pathname.startsWith("/keep-it-cold/");
}

export async function startProxy(port, tls) {
  assert.ok(Number.isInteger(port) && port >= 1024 && port <= 65535);
  const server = createServer(
    { key: readFileSync(tls + "/server-key.pem"), cert: readFileSync(tls + "/server.pem") },
    (req, res) => {
      const options = proxyOptions(req, port);
      if (!options) return res.writeHead(404).end();
      const child = request(options, (reply) => {
        if (!relayable(reply)) {
          reply.destroy();
          return res.writeHead(502).end();
        }
        // Workerd's real response supplies COOP, COEP and byte-range headers.
        // Do not synthesize or correct production response headers here.
        res.writeHead(reply.statusCode, reply.headers);
        reply.pipe(res);
      });
      res.on("close", () => child.destroy());
      child.setTimeout(20000, () => child.destroy());
      child.on("error", () => {
        if (res.headersSent) res.destroy();
        else res.writeHead(502).end();
      });
      child.end();
    },
  );
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return { origin: "https://127.0.0.1:" + server.address().port, close: () => {
    server.closeAllConnections();
    server.close();
  } };
}
