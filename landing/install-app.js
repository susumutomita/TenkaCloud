(() => {
  const button = document.querySelector("#install-app");
  const status = document.querySelector("#install-app-status");
  if (!button || !status || !window.isSecureContext) return;

  const standalone = window.matchMedia("(display-mode: standalone)");
  const policy = document.permissionsPolicy || document.featurePolicy;
  // Older engines may expose the API but not recognize the new policy name.
  const knowsPolicy = policy?.features?.().includes("web-app-installation");
  const hasNativeInstall =
    typeof navigator.install === "function" &&
    (!knowsPolicy || policy.allowsFeature("web-app-installation"));
  let legacyPrompt;
  let installed = false;
  let pending = false;

  function refresh() {
    button.hidden = standalone.matches || installed || (!hasNativeInstall && !legacyPrompt);
  }

  window.addEventListener("beforeinstallprompt", (event) => {
    if (hasNativeInstall) return;
    event.preventDefault();
    legacyPrompt = event;
    refresh();
  });
  window.addEventListener("appinstalled", () => {
    installed = true;
    legacyPrompt = undefined;
    status.textContent = "";
    refresh();
  });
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
        installed = true;
      } else {
        const prompt = legacyPrompt;
        legacyPrompt = undefined;
        await prompt.prompt();
        installed = (await prompt.userChoice).outcome === "accepted";
      }
    } catch (error) {
      if (error?.name !== "AbortError") {
        status.textContent =
          document.documentElement.lang === "ja"
            ? "インストールできませんでした。このままブラウザで使えます。"
            : "Could not install. You can keep using TenkaCloud in your browser.";
      }
    } finally {
      pending = false;
      button.removeAttribute("aria-disabled");
      refresh();
    }
  });

  refresh();
})();
