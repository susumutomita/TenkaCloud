// Only the two tool panels change mode. The caller still owns the shared game
// shell and activates this only once the real practice runtime is ready.
export function mountPracticeTools(document, say = (ja) => ja) {
  const required = (id) => {
    const element = document.getElementById(id);
    if (!element) throw new Error(`Missing shared practice mount: ${id}`);
    return element;
  };
  const terminal = required("termPanel");
  const cloud = required("cloudPanel");
  const recovery = required("practiceRecoveryActions");
  const session = required("labSession");
  const replaced = [
    "investigationHint",
    "sendCold",
    "output",
    "commandToggle",
    "consoleForm",
    "completions",
    "sourceWorkspace",
    "labSignIn",
    "cloudControls",
  ].map(required);
  // The current app editor lives under cloudControls, which is replaced as a unit.
  for (const id of ["logFeedback", "incidentRecord"]) {
    const element = document.getElementById(id);
    if (element) replaced.push(element);
  }
  const serial = document.createElement("textarea");
  const consoleRoot = document.createElement("div");
  serial.id = "practiceLinuxTerminal";
  serial.className = "practice-linux";
  serial.readOnly = true; // Only the boot log is shown here; the real TTY replaces it.
  serial.spellcheck = false;
  serial.setAttribute("aria-label", say("演習用Linuxターミナル", "Practice Linux terminal"));
  consoleRoot.id = "practiceSimulatorConsole";
  consoleRoot.setAttribute("aria-label", say("演習用AWS互換コンソール", "AWS-compatible practice console"));
  for (const element of replaced) element.hidden = true;
  for (const element of terminal.querySelectorAll(".log-shortcuts")) element.hidden = true;
  terminal.append(serial);
  cloud.append(consoleRoot);
  session.textContent = say("実Simulator", "Simulator");
  return { terminal: serial, consoleRoot, recovery };
}
