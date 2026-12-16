import { say } from "./language.js";

export function showPracticeStartup(document, timers = globalThis) {
  const q = (id) => document.getElementById(id);
  const panel = q("practiceStartup");
  const status = q("practiceStartupStatus");
  const time = q("practiceStartupTime");
  const log = q("practiceStartupLog");
  const begun = timers.performance.now();
  const elapsed = () => Math.floor((timers.performance.now() - begun) / 1000);
  const clock = (seconds) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  const showTime = () => {
    time.textContent = say(
      `経過 ${clock(elapsed())}`,
      `Elapsed ${clock(elapsed())}`,
      document.documentElement?.lang,
    );
  };
  panel.hidden = false;
  status.textContent = "";
  log.replaceChildren();
  q("practiceStartupSerial").replaceChildren();
  showTime();
  const timer = timers.setInterval(showTime, 1000);
  return {
    log(message, waiting) {
      // Repeated guest checks update the log without making screen readers
      // announce the same sentence every few seconds.
      if (status.textContent !== waiting) status.textContent = waiting;
      const line = document.createElement("li");
      const timestamp = document.createElement("time");
      timestamp.dateTime = `PT${elapsed()}S`;
      timestamp.textContent = clock(elapsed());
      line.append(timestamp, message);
      log.append(line);
      if (log.children.length > 5) log.firstElementChild.remove();
    },
    finish(ready) {
      timers.clearInterval(timer);
      showTime();
      if (ready) panel.hidden = true;
    },
  };
}
