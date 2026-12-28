// D1 as the runtime brings it, with the limits that only Cloudflare's own has, and with the counts
// that an account would be charged for.
const PARAMETERS = 100;
const STATEMENT = 100_000;
const VALUE = 2_000_000;

const used = { read: 0, written: 0, stored: 0 };
const list = (value) => [value].flat();
const allowed = ({ sql, params = [] }) =>
  params.length <= PARAMETERS &&
  sql.length <= STATEMENT &&
  params.every((value) => value === null || new TextEncoder().encode(value).length <= VALUE);

export default {
  async fetch(request, env) {
    if (new URL(request.url).pathname === "/usage") return Response.json(used);
    const { method, headers } = request;
    const body = await request.text();
    if (!list(JSON.parse(body)).every(allowed))
      return Response.json({ success: false, error: "over a limit of D1: SQLITE_TOOBIG" });
    const answer = await env.D1.fetch(request.url, { method, headers, body });
    const told = await answer.text();
    for (const { meta } of list(JSON.parse(told))) {
      used.read += meta?.rows_read ?? 0;
      used.written += meta?.rows_written ?? 0;
      used.stored = meta?.size_after ?? used.stored;
    }
    return new Response(told, answer);
  },
};
