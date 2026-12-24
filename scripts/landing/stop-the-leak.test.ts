import { afterEach, describe, expect, it } from "bun:test";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { JSDOM } from "jsdom";
import { COPY } from "../../landing/stop-the-leak/copy.js";
import { createExerciseServer, SCOPES } from "../../landing/stop-the-leak/exercise-server.js";
import { openSession } from "../../landing/stop-the-leak/session.js";

const root = join(import.meta.dir, "../..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
/** runtimes/stackstack/app/access-policy.mjs at TenkaCloudChallenge 478ef020 (see README.md). */
const POLICY_SHA256 = "475120e2befa7d1a608498ce5cde234cb1f6577f817375896d47c4fc652ea0a7";

type Server = ReturnType<typeof createExerciseServer>;
interface Check {
  actor: string;
  owner: string;
  fresh: boolean;
  status: number;
  ok: boolean;
}

function observed(): Server {
  const server = createExerciseServer("ja");
  server.handle("read", { target: "self" });
  server.handle("read", { target: "other" });
  return server;
}

describe("the exercise server", () => {
  it("should judge with the unmodified evaluator of the merged exercise", () => {
    const digest = createHash("sha256")
      .update(read("landing/stop-the-leak/access-policy.mjs"))
      .digest("hex");
    expect(digest).toBe(POLICY_SHA256);
    expect(read("landing/stop-the-leak/exercise-server.js")).toContain(
      `"./access-policy.mjs?v=${POLICY_SHA256.slice(0, 10)}"`,
    );
    for (const readme of ["README.md", "README.ja.md"])
      expect(read(`landing/stop-the-leak/${readme}`)).toContain(POLICY_SHA256);
  });

  it("should pass only the owner rule and fail every rule that merely hides the leak", () => {
    const passing = SCOPES.filter((scope) => {
      const server = observed();
      server.handle("policy", { scope });
      return server.handle("verify").passed;
    });
    expect(passing).toEqual(["owner"]);
  });

  it("should read existing and new records in both directions, with new records each time", () => {
    const server = observed();
    server.handle("policy", { scope: "observed" });
    const { checks } = server.handle("verify") as { checks: Check[] };
    expect(checks).toHaveLength(8);
    expect(new Set(checks.map((c) => `${c.actor}${c.owner}${c.fresh}`)).size).toBe(8);
    // Listing the known numbers looks right for the owner until a new record appears.
    expect(checks.filter((c) => c.ok).map((c) => `${c.actor}${c.owner}${c.fresh}`)).toEqual([
      "aafalse",
      "abtrue",
      "bbfalse",
      "batrue",
    ]);
    expect(server.handle("state").ids).toHaveLength(2);
  });

  it("should not pass before both records were opened, and forget a pass when the rule changes", () => {
    const unseen = createExerciseServer("ja");
    unseen.handle("policy", { scope: "owner" });
    expect(unseen.handle("verify")).toMatchObject({ passed: false, observed: false });

    const server = observed();
    server.handle("policy", { scope: "owner" });
    expect(server.handle("verify").passed).toBe(true);
    server.handle("policy", { scope: "all" });
    expect(server.handle("state").passed).toBe(false);
    for (const [op, body] of [
      ["policy", { scope: "owner", extra: 1 }],
      ["policy", { scope: "admin" }],
      ["read", { target: "b" }],
      ["constructor", {}],
    ] as const)
      expect(() => server.handle(op, body)).toThrow();
  });
});

/** Replaces the worker's answer to one operation. */
let fault: { op: string; kind: "crash" | "silent" | "refused" } | null = null;
const liveWorkers = new Set<EventTarget>();
/** A worker stand-in on the real exercise server. */
class FakeWorker extends EventTarget {
  #server: Server | null = null;
  constructor() {
    super();
    liveWorkers.add(this);
  }
  terminate() {
    liveWorkers.delete(this);
  }
  postMessage({ id, op, body }: { id: number; op: string; body: { locale?: string } }) {
    const answer = (data: object) =>
      queueMicrotask(() => this.dispatchEvent(new MessageEvent("message", { data })));
    if (fault?.op === op) {
      const { kind } = fault;
      if (kind === "crash") queueMicrotask(() => this.dispatchEvent(new Event("error")));
      if (kind === "refused") answer({ id, failed: true });
      return;
    }
    if (op === "start") this.#server = createExerciseServer(body.locale);
    answer({ id, result: this.#server?.handle(op === "start" ? "state" : op, body) });
  }
}
const createWorker = () => new FakeWorker() as unknown as Worker;

afterEach(() => {
  fault = null;
  liveWorkers.clear();
});

describe("the session with the worker", () => {
  it("should reject instead of answering when the worker crashes or stays silent", async () => {
    for (const kind of ["crash", "silent"] as const) {
      const lost: string[] = [];
      const session = openSession("ja", { createWorker, onLost: (why: string) => lost.push(why) });
      await session.started;
      fault = { op: "verify", kind };
      await expect(session.send("verify")).rejects.toThrow(
        kind === "crash" ? "crashed" : "timeout",
      );
      expect(lost).toEqual([kind === "crash" ? "crashed" : "timeout"]);
      expect(liveWorkers.size).toBe(0);
      await expect(session.send("state")).rejects.toThrow("closed");
      fault = null;
    }
  });

  it("should keep sessions apart and end only the one that is closed", async () => {
    const [first, second] = [0, 1].map(() => openSession("ja", { createWorker }));
    const [a, b] = await Promise.all([first.started, second.started]);
    expect(a.ids).not.toEqual(b.ids);
    await first.send("read", { target: "other" });
    first.close();
    expect(liveWorkers.size).toBe(1);
    expect(await second.send("state")).toMatchObject({ sawLeak: false, ids: b.ids });
  });
});

describe("the page", () => {
  const html = read("landing/stop-the-leak/index.html");

  it("should carry the same strings statically and in both languages, without a time claim", () => {
    const { document } = new JSDOM(html).window;
    for (const node of document.querySelectorAll<HTMLElement>("[data-t]"))
      expect(node.textContent).toBe(COPY.ja[node.dataset.t as "title"]);
    const shape = (value: unknown): unknown =>
      typeof value === "object" && value
        ? Object.fromEntries(Object.entries(value).map(([key, child]) => [key, shape(child)]))
        : typeof value;
    expect(shape(COPY.en)).toEqual(shape(COPY.ja));
    expect(`${html}${JSON.stringify(COPY)}`).not.toMatch(/[3３三]\s*分|three[- ]minute|3[- ]min/iu);
    expect(COPY.ja.where).toContain("このブラウザーのタブの中で動くプログラム");
    expect(COPY.en.where).toContain("a program running inside this browser tab");
  });

  it("should allow no connection, inline code or outside resource", () => {
    const { document } = new JSDOM(html).window;
    const policy = document
      .querySelector('meta[http-equiv="Content-Security-Policy"]')
      ?.getAttribute("content");
    expect(policy).toContain("default-src 'none'");
    expect(policy).toContain("connect-src 'none'");
    expect(policy).toContain("worker-src 'self'");
    expect(policy).not.toMatch(/unsafe|https?:|\*/u);
    expect(
      document.querySelectorAll("script:not([src]), style, [style], input, form"),
    ).toHaveLength(0);
    for (const node of document.querySelectorAll("script[src], link[rel=stylesheet], img"))
      expect(node.getAttribute("src") ?? node.getAttribute("href")).toMatch(/^\.\.?\//u);
    for (const file of ["app.js", "session.js", "server-worker.js", "exercise-server.js"])
      expect(read(`landing/stop-the-leak/${file}`)).not.toMatch(
        /fetch\(|XMLHttpRequest|sendBeacon|WebSocket|gtag|localStorage|sessionStorage|innerHTML/u,
      );
  });

  it("should reach the pass only through a verdict, and call a lost server unverified", async () => {
    const dom = new JSDOM(html, { url: "https://preview.example/stop-the-leak/?lang=ja" });
    const { document } = dom.window;
    dom.window.HTMLElement.prototype.scrollIntoView = () => undefined;
    const globals = {
      document,
      location: dom.window.location,
      history: dom.window.history,
      matchMedia: () => ({ matches: true }),
      scrollTo: () => undefined,
      Worker: FakeWorker,
    };
    const before = Object.fromEntries(
      Object.keys(globals).map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)]),
    );
    for (const [key, value] of Object.entries(globals))
      Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
    const node = (id: string) => document.getElementById(id) as HTMLButtonElement;
    const settle = () => new Promise((resolve) => setTimeout(resolve, 5));
    const press = async (id: string) => {
      expect(node(id).disabled).toBe(false);
      node(id).click();
      await settle();
    };
    const play = async (scope: string) => {
      for (const id of ["read-self", "read-other"]) await press(id);
      document.querySelector<HTMLInputElement>(`input[value="${scope}"]`)?.click();
      await press("apply");
      await press("verify");
    };
    try {
      await import(`../../landing/stop-the-leak/app.js?test=${Date.now()}`);
      await settle();
      expect(node("step-2-body").hidden).toBe(true);
      await play("deny");
      expect(node("result-title").textContent).toBe(COPY.ja.failed);
      expect(node("result").textContent).toContain(COPY.ja.ownBlocked);
      expect(node("learning").hidden).toBe(true);

      await press("restart");
      expect(liveWorkers.size).toBe(1);
      expect(node("step-2-body").hidden).toBe(true);
      await play("owner");
      expect(node("result-title").textContent).toBe(COPY.ja.passed);
      expect(node("learning").hidden).toBe(false);

      for (const kind of ["crash", "refused"] as const) {
        fault = { op: "verify", kind };
        await press("verify");
        expect(node("lost").hidden).toBe(false);
        expect(node("result").textContent).toBe("");
        expect(node("learning").hidden).toBe(true);
        fault = null;
        await press("lost-restart");
        expect(node("lost").hidden).toBe(true);
      }
    } finally {
      for (const [key, descriptor] of Object.entries(before))
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      dom.window.close();
    }
  });

  it("should be listed where search engines and assistants look", () => {
    expect(read("landing/sitemap.xml")).toContain(
      "<loc>https://tenkacloud.com/stop-the-leak/</loc>",
    );
    for (const path of ["landing/llms.txt", "landing/llms-full.txt"])
      expect(read(path)).toContain("https://tenkacloud.com/stop-the-leak/?lang=ja");
  });
});
