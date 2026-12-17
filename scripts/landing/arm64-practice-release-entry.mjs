// Copied into the immutable ARM64 runtime pack by the release builder.
import { createKernel } from "./sdk/web.mjs";
import { Terminal } from "./xterm.mjs";
import { FitAddon } from "./addon-fit.mjs";
import { startArm64Game } from "./arm64-game.mjs";
import { mountParticipantConsole } from "./arm64-console-frame.mjs";
import { createArm64PracticeEntry } from "./arm64-practice-entry.mjs";
import { manifestPin } from "./runtime-pin.mjs";

export const startSharedPractice = createArm64PracticeEntry({
  createKernel,
  distro: "/keep-it-cold/arm64-image",
  Terminal,
  FitAddon,
  compose: startArm64Game,
  mountParticipantConsole,
  manifestURL: new URL("arm64-assets.json", import.meta.url),
  manifestPin,
});
