import { ARM64_PRACTICE_REGION } from "./arm64-console-logs-request.mjs";
import { mountSimulatorConsole } from "./embedded-console.js";

if (window !== window.top && window.parent.location.origin === window.location.origin) {
  Object.defineProperty(window, "mountTenkaConsole", {
    value(callbacks, lang) {
      const language = lang === "ja" ? "ja" : "en";
      document.documentElement.lang = language;
      return mountSimulatorConsole(document.getElementById("console"), {
        ...callbacks,
        language,
        readOnlyLogs: true,
        defaultRegion: ARM64_PRACTICE_REGION,
      });
    },
  });
}
