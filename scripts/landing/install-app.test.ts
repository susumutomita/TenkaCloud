import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const landing = new URL("../../landing/", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, landing), "utf8");

interface LegacyPrompt {
  preventDefault(): void;
  prompt(): Promise<void>;
  userChoice: Promise<{ outcome: string }>;
}
interface FixtureOptions {
  install?: () => Promise<void>;
  standalone?: boolean;
  lang?: "ja" | "en";
  allowed?: boolean;
}

function controls({
  install,
  standalone = false,
  lang = "ja",
  allowed = true,
}: FixtureOptions = {}) {
  let click = (): Promise<void> => Promise.reject(new Error("Missing click handler"));
  let onLegacy = (_event: LegacyPrompt): void => {
    throw new Error("Missing legacy handler");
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
      matchMedia: () => ({ matches: standalone, addEventListener: () => undefined }),
      addEventListener: (name: string, handler: (event: LegacyPrompt) => void) => {
        if (name === "beforeinstallprompt") onLegacy = handler;
      },
    },
    document: {
      documentElement: { lang },
      permissionsPolicy: { features: () => ["web-app-installation"], allowsFeature: () => allowed },
      querySelector: (selector: string) => (selector === "#install-app" ? button : status),
    },
  });
  return { button, status, click, onLegacy };
}

test("both pages declare the same standalone app and the manifest links real PNGs", () => {
  for (const page of ["index.html", "index.en.html"]) {
    expect(read(page)).toContain('rel="manifest" href="./manifest.webmanifest"');
  }
  const manifest = JSON.parse(read("manifest.webmanifest")) as {
    id: string;
    start_url: string;
    scope: string;
    display: string;
    icons: { src: string; sizes: string }[];
  };
  expect(manifest).toMatchObject({
    id: "/tenkacloud",
    start_url: "./",
    scope: "./",
    display: "standalone",
  });
  expect(manifest.icons).toHaveLength(2);
  for (const { src, sizes } of manifest.icons) {
    const png = readFileSync(new URL(src, landing));
    expect(png.subarray(1, 4).toString()).toBe("PNG");
    expect(`${png.readUInt32BE(16)}x${png.readUInt32BE(20)}`).toBe(sizes);
  }
});

test("native prompt is opt-in, never duplicates in flight, and disappears on success", async () => {
  let requests = 0;
  const confirmation = Promise.withResolvers<undefined>();
  const { click, button } = controls({
    install: () => {
      requests++;
      return confirmation.promise;
    },
  });
  expect(button.hidden).toBe(false);
  expect(requests).toBe(0);
  const firstClick = click();
  await click();
  expect(requests).toBe(1);
  confirmation.resolve(undefined);
  await firstClick;
  expect(button.hidden).toBe(true);
});

test("a canceled prompt preserves browsing and a failure reports the page language", async () => {
  const dismissed = controls({ install: () => Promise.reject(new DOMException("", "AbortError")) });
  await dismissed.click();
  expect(dismissed.button.hidden).toBe(false);
  expect(dismissed.status.textContent).toBe("");

  const failed = controls({ lang: "en", install: () => Promise.reject(new Error("unavailable")) });
  await failed.click();
  expect(failed.status.textContent).toContain("keep using TenkaCloud");
});

test("unsupported, standalone and policy-blocked views have no dead button", async () => {
  const legacy = controls();
  const install = () => Promise.resolve();
  const standalone = controls({ standalone: true, install });
  const blocked = controls({ allowed: false, install });
  for (const view of [legacy, standalone, blocked]) expect(view.button.hidden).toBe(true);

  let requested = false;
  const confirmation = Promise.withResolvers<{ outcome: string }>();
  let defaultPrevented = false;
  legacy.onLegacy({
    preventDefault: () => {
      defaultPrevented = true;
    },
    prompt: () => {
      requested = true;
      return Promise.resolve();
    },
    userChoice: confirmation.promise,
  });
  expect(defaultPrevented).toBe(true);
  expect(requested).toBe(false);
  expect(legacy.button.hidden).toBe(false);
  const click = legacy.click();
  expect(requested).toBe(true);
  confirmation.resolve({ outcome: "accepted" });
  await click;
  expect(legacy.button.hidden).toBe(true);
});
