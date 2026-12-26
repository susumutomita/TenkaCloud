import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
function make(...args: string[]) {
  return spawnSync("/usr/bin/make", ["--no-print-directory", ...args], {
    cwd: root,
    env: process.env,
    encoding: "utf8",
  });
}
test("default bilingual help includes hosting, catalog updates and development commands", () => {
  for (const language of ["en", "ja"]) {
    const result = make("help", `HELP_LANG=${language}`);
    expect(result.status).toBe(0);
    expect([...result.stdout.matchAll(/^ {2}([a-z-]+)\s/gmu)].map((match) => match[1])).toEqual([
      "local",
      "down",
      "local-reset",
      "local-clear",
      "catalog-download",
      "catalog-prepare",
      "validate-problems",
      "build",
      "install",
      "test",
      "lint",
      "before-commit",
    ]);
    expect(result.stdout).toContain(language === "ja" ? "開発用" : "Development");
    expect(result.stdout).toContain(
      language === "ja" ? "問題ソース・カタログ更新" : "Problem sources and catalog updates",
    );
    expect(result.stdout).not.toContain("SaaS");
    expect(result.stdout).not.toContain("Phase 1");
    expect(result.stdout).not.toContain("test-root");
    expect(result.stdout).not.toMatch(/legacy|従来|旧方式/iu);
  }
});
test("VS Code hosting tasks use supported Make targets", () => {
  const configuration = JSON.parse(readFileSync(join(root, ".vscode/tasks.json"), "utf8")) as {
    tasks: { command: string; label: string; detail: string }[];
  };
  expect(configuration.tasks.length).toBeGreaterThan(0);
  for (const task of configuration.tasks) {
    const target = /^make ([a-z-]+)$/u.exec(task.command)?.[1];
    expect(target).toBeDefined();
    expect(target).not.toBe("host");
    expect(make("-n", target ?? "").status).toBe(0);
    expect(task.detail).toContain(task.command);
  }
  const local = configuration.tasks.find((task) => task.command === "make local");
  expect(local?.label).toContain("ローカル開催");
  expect(local?.detail).toContain("local hosting");
});
test("local-reset reaches only key rotation, not shutdown", () => {
  const result = make("-n", "local-reset", "LOCAL_ARGS=--data /tmp/synthetic-host");
  expect(result.status).toBe(0);
  expect(result.stdout).toContain("tenkacloud reset --data /tmp/synthetic-host");
  expect(result.stdout).not.toContain("tenkacloud down");
});
test("retired targets are removed without dropping root or security tests", () => {
  for (const target of [
    "local-down",
    "test-root",
    "security-harness-demo",
    "host",
    "saas",
    "deploy-saas",
    "pack-install",
    "pack-list",
    "pack-activate",
    "pack-deactivate",
    "deploy",
    "destroy",
    "destroy-all",
    "turso-reset",
  ])
    expect(make("-n", target).status).not.toBe(0);
  const pkg = JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8")) as {
    scripts: Record<string, string>;
  };
  expect(pkg.scripts.test).toContain("bun run test:root");
  expect(pkg.scripts["test:root"]).toBe(
    "bun run test:scripts && bun run test:authoring && bun run test:host && bun run test:keep-it-cold",
  );

  expect(pkg.scripts["test:keep-it-cold"]).toBe(
    "node --test examples/keep-it-cold/*.test.mjs examples/keep-it-cold/practice/*.test.mjs",
  );
  expect(pkg.scripts["test:scripts"]).toContain("./scripts/security/*.test.ts");
  expect(
    readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8"),
  ).toContain("run: bun run test:root");
  const developer = make("help", "HELP_SCOPE=developer");
  expect(developer.status).toBe(0);
  expect(developer.stdout).toContain("before-commit");
  expect(developer.stdout).not.toContain("security-harness-demo");
});

test("fast script checks preserve every root group while required CI retains all host regressions", () => {
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as {
    scripts: Record<string, string>;
  };
  const fast = pkg.scripts["test:scripts"] ?? "";
  const command = fast.split(" && ").find((entry) => entry.startsWith("bun test "));
  expect(command?.split(" ").slice(2)).toEqual([
    "./scripts/landing/*.test.ts",
    "./scripts/workspace/*.test.ts",
    "./scripts/release/*.test.ts",
    "./scripts/quality/*.test.ts",
    "./scripts/ops/*.test.ts",
    "./scripts/tests/*.test.ts",
    "./scripts/security/*.test.ts",
  ]);
  expect(fast).toContain("bun run release:check");
  expect(fast).toContain("generate-landing-locales.ts --check");
  expect(fast).toContain("generate-landing-docs.ts --check");
  expect(fast).not.toContain("test:host");
  expect(fast).not.toContain("test:authoring");
  expect(pkg.scripts["test:host"]).toBe("bun test ./scripts/host-build/*.test.ts");
  expect(pkg.scripts["test:rust"]).toContain("cargo test --workspace");
  const result = make("-n", "test-scripts");
  expect(result.status).toBe(0);
  expect(result.stdout.trim()).toBe("bun run test:scripts");
});

test("the four development targets retain safe installation and the complete verification path", () => {
  const install = make("-n", "install");
  expect(install.status).toBe(0);
  expect(install.stdout).toContain("bun install --ignore-scripts");
  const tests = make("-n", "test");
  expect(tests.status).toBe(0);
  expect(tests.stdout).toContain("bun run test");
  for (const target of ["lint", "before-commit"]) {
    const result = make("-n", target);
    expect(result.status).toBe(0);
    for (const check of ["lint:md", "lint:text", "lint:format", "lint:eslint-scope", "lint:ts"])
      expect(result.stdout).toContain(`bun run ${check}`);
    if (target === "before-commit") {
      expect(result.stdout).toContain("bun run dead-code");
      expect(result.stdout).toContain("bun run test:changed");
    }
  }
});

test("the local host is built from the selected catalog, then started with only its own options", () => {
  expect(make("-n", "catalog-download").stdout).toContain("catalog download catalog-sources.json");
  expect(make("-n", "validate-problems").stdout).toContain("catalog validate");
  expect(make("-n", "build").stdout).toContain("catalog prepare");
  const steps = [
    'bun run catalog download "mine.json"',
    "bun run build:host",
    "cargo build --profile local",
    "tenkacloud start --lan 100.96.12.34 --unsafe-lan",
  ];
  const start = (...options: string[]) =>
    make(
      "-n",
      "local",
      "CATALOG_SOURCES=mine.json",
      `LOCAL_ARGS=${[...options, "--lan 100.96.12.34", "--unsafe-lan"].join(" ")}`,
    ).stdout;
  const positions = steps.map((step) => start().indexOf(step));
  expect(positions).not.toContain(-1);
  expect(positions).toEqual([...positions].sort((left, right) => left - right));
  const rebuilt = start("--no-build");
  expect(rebuilt).toContain(steps[3]);
  for (const step of steps.slice(0, 3)) expect(rebuilt).not.toContain(step);
});
