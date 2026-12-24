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
  "#startWithoutHints": "Start without hints",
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
  "#terminalDockLabel": "Terminal",
  "#closeTerminalDock": "Close",
  "#expandConsole": "Expand console",
  "[data-tool-exit]": "Return to exercise",
  "#cloudPanel h2": "AWS practice console",
  "#labSignIn .tag": "Simulation",
  "#teamChatTitle": "Kitchen and operations chat",
  "#chatHistory": "History",
  "#operationsStatus h2": "System status",
  "#operationsStatus .readout span": "Temperature received by the kitchen",
  "#deviceTitle": "Fridge control panel",
  "#mapWriteLogs": "Inspect this event in Logs",
  "[data-read-log=logs]": "Recent activity",
  "#commandToggle": "Enter a command",
  "#consoleForm button": "Run",
  "#lambdaDriftNote":
    "Your fixed code is still here, but AWS is running the older Lambda version. Deploy the fix again to restore it.",
  "#sourceWorkspace label small": "Inventory search",
  "#debriefTitle": "What happened?",
  "#debriefAppTitle": "App vulnerability: search input became a database instruction",
  "#debriefAppFix": "Pass the search term separately from the SQL so it is treated as data.",
  "#debriefCloudTitle": "Infrastructure vulnerability: an IAM access key leaked from public S3",
  "#debriefCloudFix":
    "Make the bucket private, deactivate the exposed key and deploy the fixed Lambda version again. Then verify cooling and monitoring.",
  "#debriefNotReached": "Not reached this round",
  "#chooseBound": "Apply suggested fix",
  "#deployFile": "Deploy the fix",
  "[data-act=bucket-private]": "Make the S3 bucket private",
  "#fixOps": "Deactivate selected access key",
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
  "#ackHackAlert": ["data-tip", "Close the alert and resume the timer."],
  "#practiceHintDeeper": ["data-tip", "Show or hide more detail for this stage."],
  "#practiceHintBack": ["data-tip", "See the guidance for the previous stage."],
  "#practiceHintNext": ["data-tip", "See the guidance for the next stage."],
  "#practiceHintClose": ["data-tip", "Close the hint and resume the timer."],
  "#openPracticeHint": ["data-tip", "Open the guidance for the current stage again."],
  "#sendCold": [
    "data-tip",
    "Reset the fridge to 4\u00b0C. This starts cooling but doesn't fix the cause.",
  ],
  "[data-read-log=logs]": ["data-tip", "Show recent activity."],
  "[aria-controls=consoleForm]": ["data-tip", "Open the command input."],
  "#chooseBound": ["data-tip", "Insert a fix that treats the search term as data."],
  "#deployFile": ["data-tip", "Deploy the code to the exercise."],
  "#labLogin": ["data-tip", "Sign in to the exercise account."],
  "#cloudFile": ["data-tip", "Open the app code and fix the inventory search."],
  "[data-act=bucket-private]": ["data-tip", "Block public access to this S3 bucket."],
  "#fixOps": ["data-tip", "Deactivate the selected training access key."],
  "[data-act=check]": ["data-tip", "Check that all recovery steps are complete."],
  "#mapCloud": ["data-tip", "Open the AWS practice console."],
  "#mapDevice": ["data-tip", "Open the fridge control panel."],
  "#mapThreat": ["data-tip", "Open the suspicious event in Logs."],
  "#mapWriteLogs": ["data-tip", "Inspect this event in Logs."],
  "#chatHistory": ["data-tip", "Show earlier team messages."],
  '[data-read-log="cat logs/app.log"]': [
    "data-tip",
    "See what changed the temperature through the app.",
  ],
  '[data-read-log="cat logs/aws-changes.log"]': ["data-tip", "See what changed in AWS."],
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
  "#logsTab": [
    "data-tip",
    "Check when the temperature changed and inspect the app and AWS history.",
  ],
  "#awsTab": ["data-tip", "Open the simulated AWS console."],
  "#startStory": ["data-tip", "Start the exercise and check the refrigerator."],
  "#startWithoutHints": ["data-tip", "Start the exercise without guidance."],
  "#reopenStory": ["data-tip", "Read the mission and current situation."],
  "#start": ["data-tip", "Restart the exercise."],
  "#closeStory": ["data-tip", "Close the mission description."],
  "#playAgain": ["data-tip", "Start the exercise again."],
  "#floatTerm": ["data-tip", "Move the terminal panel."],
  "#expandTerminal": ["data-tip", "Expand the terminal to fill the screen."],
  "#terminalDockTrigger": ["data-tip", "Open the terminal at the bottom of the screen."],
  "#closeTerminalDock": [
    "data-tip",
    "Close the terminal without ending the session or clearing its history.",
  ],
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
  const takeaway = document.querySelector(".debrief-takeaway");
  const headline = takeaway.querySelector("strong");
  headline.textContent = "Resetting to 4°C is first aid.";
  takeaway.replaceChildren(
    headline,
    " To prevent a repeat, fix the app, block public access to S3, and deactivate the exposed IAM access key.",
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
