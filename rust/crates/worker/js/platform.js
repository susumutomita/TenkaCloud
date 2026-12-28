// The platform's half of the service: everything that only JavaScript can reach in a Worker.
import battles from "./battles.js";
import surroundings from "./engine.js";
import { compare, sha256 } from "./service.js";

export const report = (error) =>
  console.error(error instanceof Error ? error.message : String(error));

class Incoming {
  #body;
  constructor(answer) {
    this.status = answer.status;
    this.headers = [...answer.headers].flat();
    this.#body = answer.body?.getReader();
  }
  async next() {
    const part = await this.#body?.read();
    return part?.value;
  }
  cancel() {
    this.#body?.cancel().catch(report);
  }
}

let load;
export const port = {
  now: () => Date.now(),
  random: (length) => crypto.getRandomValues(new Uint8Array(length)),
  log: (message) => console.log(message),
  sleep: (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)),
  async send(method, url, pairs, body) {
    const headers = new Headers();
    for (let index = 0; index < pairs.length; index += 2)
      if (pairs[index].toLowerCase() !== "host") headers.append(pairs[index], pairs[index + 1]);
    const content = method === "GET" ? undefined : body;
    return new Incoming(await fetch(url, { method, headers, body: content, redirect: "manual" }));
  },
  plugin(digest) {
    if (!Object.hasOwn(battles, digest)) return undefined;
    load ??= surroundings({ sha256, compare });
    return load(battles[digest]);
  },
};

/** The port of a Worker to which this D1 `database` is bound. */
export const bound = (database) => ({
  ...port,
  async batch(statements) {
    const prepare = ({ sql, params }) => database.prepare(sql).bind(...params);
    const answers = await database.batch(JSON.parse(statements).map(prepare));
    // No statement has two columns of one name.
    const rows = answers.map(({ results }) => results.map((row) => Object.values(row)));
    return JSON.stringify(rows);
  },
});

export class Exchange {
  #request;
  constructor(request, remote) {
    const url = new URL(request.url);
    this.#request = request;
    this.method = request.method;
    this.target = `${url.pathname}${url.search}`;
    this.headers = [...request.headers].flat();
    this.remote = remote;
  }
  async body(limit) {
    if (Number(this.#request.headers.get("content-length") ?? 0) > limit) return undefined;
    const parts = [];
    let length = 0;
    for await (const part of this.#request.body ?? []) {
      length += part.length;
      if (length > limit) return undefined;
      parts.push(part);
    }
    const body = new Uint8Array(length);
    let offset = 0;
    for (const part of parts) {
      body.set(part, offset);
      offset += part.length;
    }
    return body;
  }
}
