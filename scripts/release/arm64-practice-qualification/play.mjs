import { chromium } from "playwright";
import { startProxy } from "./https-proxy.mjs";
import { playDefensiveJourney } from "./journey.mjs";

const proxy = await startProxy(8789, process.argv[2]);
const seen = { errors: [], outside: [], missing: [] };
let phase = "launch";
const log = (name) => {
  phase = name;
  console.log(new Date().toISOString(), name);
};
let browser;
try {
  browser = await chromium.launch({ headless: true, chromiumSandbox: true });
  await playDefensiveJourney({ browser, origin: proxy.origin, log, seen });
  console.log("PASS: complete defensive journey on this exact build");
} catch (error) {
  // The build is from public sources with synthetic data only, so the reason of
  // the failed step may be shown. Page contents and downloads are not.
  console.error("FAIL:", phase, error.name, String(error.message).split("\n", 3).join(" | "), JSON.stringify({
    pageErrors: seen.errors.length, blockedExternalRequests: seen.outside.length, badStatus: seen.missing,
  }));
  process.exitCode = 1;
} finally {
  await browser?.close();
  proxy.close();
}
