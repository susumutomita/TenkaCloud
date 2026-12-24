import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const landing = new URL("../../landing/", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, landing), "utf8");

interface InstallPrompt {
  preventDefault(): void;
  prompt(): Promise<void>;
  userChoice: Promise<{ outcome: string }>;
}
interface FixtureOptions {
  install?: () => Promise<void>;
  /** Whether the browser fires beforeinstallprompt, as Chromium does. */
  announces?: boolean;
  standalone?: boolean;
  lang?: "ja" | "en";
  allowed?: boolean;
}

function controls({
  install,
  announces = true,
  standalone = false,
  lang = "ja",
  allowed = true,
}: FixtureOptions = {}) {
  let click = (): Promise<void> => Promise.reject(new Error("Missing click handler"));
  const handlers = new Map<string, (event?: InstallPrompt) => void>();
  const send = (name: string, event?: InstallPrompt) => {
    const handler = handlers.get(name);
    if (!handler) throw new Error(`Missing ${name} handler`);
    handler(event);
  };
  const status = { textContent: "" };
  const button = {
    hidden: true,
    setAttribute: () => undefined,
    removeAttribute: () => undefined,
    addEventListener: (_name: string, listener: () => Promise<void>) => {
      click = listener;
    },
  };
  // eslint-disable-next-line sonarjs/code-eval -- Only the checked-in script runs against controlled browser test doubles.
  runInNewContext(read("install-app.js"), {
    navigator: { install },
    window: {
      isSecureContext: true,
      ...(announces ? { onbeforeinstallprompt: null } : {}),
      matchMedia: () => ({ matches: standalone, addEventListener: () => undefined }),
      addEventListener: (name: string, handler: (event?: InstallPrompt) => void) => {
        handlers.set(name, handler);
      },
    },
    document: {
      documentElement: { lang },
      permissionsPolicy: { features: () => ["web-app-installation"], allowsFeature: () => allowed },
      querySelector: (selector: string) => (selector === "#install-app" ? button : status),
    },
  });
  return { button, status, click: () => click(), send };
}

function installPrompt(outcome: "accepted" | "dismissed") {
  const calls: string[] = [];
  const event: InstallPrompt = {
    preventDefault: () => {
      calls.push("preventDefault");
    },
    prompt: () => {
      calls.push("prompt");
      return Promise.resolve();
    },
    userChoice: Promise.resolve({ outcome }),
  };
  return { calls, event };
}

test("both pages declare the same standalone app and the manifest links real PNGs", () => {
  for (const page of ["index.html", "index.en.html"]) {
    expect(read(page)).toContain('rel="manifest" href="./manifest.webmanifest"');
  }
  const manifest = JSON.parse(read("manifest.webmanifest")) as {
    id: string;
    lang: string;
    start_url: string;
    scope: string;
    display: string;
    theme_color: string;
    icons: { src: string; sizes: string; purpose: string }[];
  };
  expect(manifest).toMatchObject({
    id: "/tenkacloud",
    lang: "ja",
    start_url: "./",
    scope: "./",
    display: "standalone",
  });
  expect(read("index.html")).toContain(
    `<meta name="theme-color" content="${manifest.theme_color}" />`,
  );
  expect(manifest.icons.map(({ sizes, purpose }) => `${sizes} ${purpose}`)).toEqual([
    "192x192 any",
    "512x512 any",
    "512x512 maskable",
  ]);
  for (const { src, sizes, purpose } of manifest.icons) {
    const png = readFileSync(new URL(src, landing));
    expect(png.subarray(1, 4).toString()).toBe("PNG");
    expect(`${png.readUInt32BE(16)}x${png.readUInt32BE(20)}`).toBe(sizes);
    // Launchers crop a maskable icon to their own shape, so it has no transparent corners.
    if (purpose === "maskable") expect(png[25]).toBe(2);
  }
});

test("native prompt is opt-in, never duplicates in flight, and reports success", async () => {
  let requests = 0;
  const confirmation = Promise.withResolvers<undefined>();
  const { click, button, status, send } = controls({
    install: () => {
      requests++;
      return confirmation.promise;
    },
  });
  const { calls, event } = installPrompt("accepted");
  send("beforeinstallprompt", event);
  expect(button.hidden).toBe(false);
  expect(requests).toBe(0);
  const firstClick = click();
  await click();
  expect(requests).toBe(1);
  confirmation.resolve(undefined);
  await firstClick;
  expect(button.hidden).toBe(true);
  expect(status.textContent).toBe("インストールしました。");
  expect(calls).toEqual(["preventDefault"]);
});

test("a canceled prompt preserves browsing and a failure reports the page language", async () => {
  const dismissed = controls({
    announces: false,
    install: () => Promise.reject(new DOMException("", "AbortError")),
  });
  await dismissed.click();
  expect(dismissed.button.hidden).toBe(false);
  expect(dismissed.status.textContent).toBe("");

  const failed = controls({
    announces: false,
    lang: "en",
    install: () => Promise.reject(new Error("unavailable")),
  });
  await failed.click();
  expect(failed.status.textContent).toContain("keep using TenkaCloud");
});

test("unsupported, installed, standalone and policy-blocked views have no dead button", () => {
  const install = () => Promise.resolve();
  const unsupported = controls({ announces: false });
  // Chromium has navigator.install but sends no event once the app is installed.
  const installed = controls({ install });
  const standalone = controls({ standalone: true, install });
  standalone.send("beforeinstallprompt", installPrompt("accepted").event);
  const blocked = controls({ announces: false, allowed: false, install });
  for (const view of [unsupported, installed, standalone, blocked]) {
    expect(view.button.hidden).toBe(true);
  }
  expect(controls({ announces: false, install }).button.hidden).toBe(false);
});

test("the event prompt is used once and appinstalled confirms the installation", async () => {
  const { button, status, click, send } = controls();
  const first = installPrompt("dismissed");
  send("beforeinstallprompt", first.event);
  expect(first.calls).toEqual(["preventDefault"]);
  expect(button.hidden).toBe(false);
  await click();
  expect(first.calls).toEqual(["preventDefault", "prompt"]);
  expect(button.hidden).toBe(true);
  expect(status.textContent).toBe("");

  send("beforeinstallprompt", installPrompt("accepted").event);
  expect(button.hidden).toBe(false);
  await click();
  expect(button.hidden).toBe(true);
  expect(status.textContent).toBe("");
  send("appinstalled");
  expect(status.textContent).toBe("インストールしました。");
});
