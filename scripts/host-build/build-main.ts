import { fileURLToPath } from "node:url";
import { buildHosting } from "./build";

const [mode, ...rest] = process.argv.slice(2);
if (rest.length > 0 || (mode !== undefined && mode !== "--summary")) {
  console.error("Usage: bun run build:host [--summary]");
  process.exitCode = 2;
} else {
  const root = fileURLToPath(new URL("../../", import.meta.url));
  try {
    await buildHosting(root, mode === undefined ? "full" : "summary");
  } catch (error) {
    console.error(error);
    process.exitCode = 1;
  }
}
