import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

/** Writes a valid pack with the single problem `hello-world`, as `tenkacloud pack init` does. */
export function writeStarterPack(directory: string, id = "com.example.starter"): void {
  const runtime = { provider: "aws", engine: "cloudformation" };
  const files = {
    "tenkacloud-pack.json": {
      schemaVersion: 1,
      id,
      version: "0.1.0",
      core: "^1.0.0",
      title: "Starter pack",
      description: "Edit the metadata and artifact, then validate.",
      license: "Apache-2.0",
      problemsRoot: "problems",
      requiredRuntimes: [runtime],
    },
    "problems/challenges/hello-world/metadata.json": {
      id: "hello-world",
      title: "Hello World",
      category: "challenges",
      description: "A starter problem.",
      runtime: { ...runtime, entry: "template.yaml" },
    },
  };
  for (const [name, content] of Object.entries(files)) {
    const path = join(directory, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, `${JSON.stringify(content, null, 2)}\n`);
  }
  writeFileSync(
    join(directory, "problems/challenges/hello-world/template.yaml"),
    "Resources: {}\n",
  );
}
