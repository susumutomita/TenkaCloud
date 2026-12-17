(() => {
  const button = document.querySelector("#install-app");
  const status = document.querySelector("#install-app-status");
  if (!button || !status || !window.isSecureContext) return;

  const MESSAGES = {
    ja: {
      installed: "インストールしました。",
      failed: "インストールできませんでした。このままブラウザで使えます。",
    },
    en: {
      installed: "Installed.",
      failed: "Could not install. You can keep using TenkaCloud in your browser.",
    },
  };
  const standalone = window.matchMedia("(display-mode: standalone)");
  const policy = document.permissionsPolicy || document.featurePolicy;
  // Older engines may expose the API but not recognize the new policy name.
  const knowsPolicy = policy?.features?.().includes("web-app-installation");
  const hasNativeInstall =
    typeof navigator.install === "function" &&
    (!knowsPolicy || policy.allowsFeature("web-app-installation"));
  // The event fires only while the app can be installed and is not installed yet. Where the
  // browser has it, wait for it even if navigator.install exists: the method alone cannot tell
  // an installed app from an installable one.
  const announcesAvailability = "onbeforeinstallprompt" in window;
  let promptEvent;
  let installed = false;
  let pending = false;

  function refresh() {
    const available = promptEvent || (hasNativeInstall && !announcesAvailability);
    button.hidden = standalone.matches || installed || !available;
    if (standalone.matches) status.textContent = "";
  }

  function report(message) {
    const lang = document.documentElement.lang === "ja" ? "ja" : "en";
    status.textContent = MESSAGES[lang][message];
  }

  function markInstalled() {
    installed = true;
    promptEvent = undefined;
    report("installed");
    refresh();
  }

  window.addEventListener("beforeinstallprompt", (event) => {
    event.preventDefault();
    promptEvent = event;
    refresh();
  });
  window.addEventListener("appinstalled", markInstalled);
  standalone.addEventListener("change", refresh);

  button.addEventListener("click", async () => {
    if (pending || button.hidden) return;
    pending = true;
    button.setAttribute("aria-disabled", "true");
    status.textContent = "";

    try {
      if (hasNativeInstall) {
        // Call directly from the click: the browser requires transient activation.
        await navigator.install();
        markInstalled();
      } else {
        // A prompt event works once. The browser sends another if the visitor may be asked again.
        const prompt = promptEvent;
        promptEvent = undefined;
        await prompt.prompt();
        // appinstalled reports success; accepting only starts the installation.
        installed = (await prompt.userChoice).outcome === "accepted";
      }
    } catch (error) {
      if (error?.name !== "AbortError") report("failed");
    } finally {
      pending = false;
      button.removeAttribute("aria-disabled");
      refresh();
    }
  });

  refresh();
})();
