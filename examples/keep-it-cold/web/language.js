export function gameLanguage(url) {
  return new URL(url).searchParams.get("lang") === "en" ? "en" : "ja";
}

export function say(ja, en, language = globalThis.document?.documentElement.lang) {
  return language === "en" ? en : ja;
}

// Switch the shared game shell before the initial dialog or Simulator opens.
// Leave filenames, command names, temperatures and backend log records intact.
const english = {
  title: "Keep It Cold | TenkaCloud",
  ".bar .subtitle": "Cloud exercise",
  ".match-head .eyebrow": "TENKACLOUD BATTLE / DEFENSE EXERCISE",
  ".match-head h1": "Stop the fridge hack!",
  "#start": "Restart",
  "#reopenStory": "Read the mission",
  "#openingTitle": "Stop the fridge hack!",
  "#startStory": "Check the refrigerator",
  ".fridge-current .tc-icon-label": "Current temperature",
  ".fridge-setting .tc-icon-label": "Target temperature",
  "#sendCold": "Set the refrigerator to 4°C",
  "#practiceOpenTerminal": "Open the terminal",
  ".next-hint-label": "Next step",
  "#fridgeTab": "Refrigerator",
  "#logsTabLabel": "Logs",
  "#kitchen-title": "Kitchen",
  "#mapDevice b": "Refrigerator",
  ".scene-bottom span:nth-child(1)": "Suspicious traffic",
  ".scene-bottom span:nth-child(2)": "Normal traffic",
  ".scene-bottom span:nth-child(3)": "Blocked",
  "#termPanel h2": "Terminal",
  "#floatTerm": "Move panel",
  "#expandTerminal": "Expand terminal",
  "#expandConsole": "Expand console",
  "[data-tool-exit]": "Return to exercise",
  "#cloudPanel h2": "AWS practice console",
  "#playAgain": "Play again",
  "#viewGameBoard": "View the game board",
  "#shareFridgeResult": "Share on X",
  "#roundResult .eyebrow": "Exercise results",
  "#roundTimeMetric dt": "Clear time",
  ".outcome-metrics div:nth-child(2) dt": "Score",
  "#openPractice": "Play advanced mode",
  ".scene-top span": "Traffic map",
  ".scene-top small": "Simulation",
  "[data-act=check]": "Verify recovery",
};

const attributes = {
  "#matchMetrics [aria-label]": ["aria-label", "Time remaining"],
  "#practiceStartupLog": ["aria-label", "Startup log"],
  "#fridgeReadout": ["aria-label", "Refrigerator temperature"],
  ".match-sidebar": ["aria-label", "Exercise controls"],
  "#supplierNote": ["aria-label", "The supplier cannot deliver in time"],
  "#temperatureTrend": ["aria-label", "Steady"],
  "#surfaceTabs": ["aria-label", "Play area"],
  "#roundResult dt[aria-label=営業損失]": ["aria-label", "Sales loss"],
  "#roundWasteLabel": ["aria-label", "Food discarded"],
  "#roundCancelledLabel": ["aria-label", "Orders cancelled"],
  "#walletMeter": ["aria-label", "Loss budget remaining"],
  "#terminalDegrees": ["aria-label", "Current temperature inside the refrigerator"],
  ".scene": ["aria-label", "Simulated traffic map"],
  "#practiceOpenTerminal": ["data-tip", "Open the Linux terminal to operate the refrigerator."],
  "#fridgeTab": ["data-tip", "Check the refrigerator, food and losses."],
  "#logsTab": ["data-tip", "Open the terminal and inspect logs."],
  "#awsTab": ["data-tip", "Open the simulated AWS console."],
  "#startStory": ["data-tip", "Start the exercise and check the refrigerator."],
  "#reopenStory": ["data-tip", "Read the mission and current situation."],
  "#start": ["data-tip", "Restart the exercise."],
  "#playAgain": ["data-tip", "Start the exercise again."],
  "#floatTerm": ["data-tip", "Move the terminal panel."],
  "#expandTerminal": ["data-tip", "Expand the terminal to fill the screen."],
  "#expandConsole": ["data-tip", "Expand the AWS practice console to fill the screen."],
  "[data-tool-exit]": ["data-tip", "Return to the original panel size."],
};

export function applyGameLanguage(document, url) {
  const language = gameLanguage(url);
  document.documentElement.lang = language;
  const links = document.querySelector("#openingLanguages");
  links.setAttribute("aria-label", say("言語", "Language", language));
  for (const link of links.querySelectorAll("a[hreflang]")) {
    const translated = new URL(url);
    translated.searchParams.set("lang", link.hreflang);
    link.href = translated.href;
    if (link.hreflang === language) link.setAttribute("aria-current", "page");
  }
  if (language !== "en") return language;
  for (const [selector, label] of Object.entries(english)) {
    const el = document.querySelector(selector);
    const text = Array.from(el.childNodes).find(
      (node) => node.nodeType === 3 && node.textContent.trim(),
    );
    if (text) text.textContent = el.children.length ? ` ${label}` : label;
    else el.append(label);
  }
  for (const [selector, [name, value]] of Object.entries(attributes))
    document.querySelector(selector).setAttribute(name, value);
  const lead = document.querySelector("#openingDescription p");
  const temperature = lead.querySelector("strong");
  temperature.textContent = "70°C";
  lead.replaceChildren(
    "Someone changed the refrigerator's setting from 4°C to ",
    temperature,
    ". Find and fix the cause before the sushi ingredients become unusable.",
  );
  return language;
}

export function foodLabel(food, language) {
  const englishNames = { ice: "Ice cream", tuna: "Oma tuna", choc: "Chocolate", gratin: "Gratin" };
  return say(
    `${food.name}：残り${food.stock}、提供${food.served}、廃棄${food.lost}食`,
    `${englishNames[food.id] ?? food.name}: ${food.stock} left, ${food.served} served, ${food.lost} discarded`,
    language,
  );
}
