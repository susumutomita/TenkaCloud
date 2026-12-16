import { mountSimulatorConsole } from "./embedded-console.js";

if (window !== window.top && window.parent.location.origin === window.location.origin) {
  Object.defineProperty(window, "mountTenkaConsole", {
    value(callbacks, lang) {
      document.documentElement.lang = lang === "ja" ? "ja" : "en";
      return mountSimulatorConsole(document.getElementById("console"), {
        ...callbacks,
        readOnlyLogs: true,
        defaultRegion: "ap-northeast-1",
      });
    },
  });
}
