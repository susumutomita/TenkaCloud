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
  expect(pkg.scripts["test:keep-it-cold"]).toBe(
    "node --test examples/keep-it-cold/*.test.mjs examples/keep-it-cold/practice/*.test.mjs",
  );
  const developer = make("help", "HELP_SCOPE=developer");
  expect(developer.status).toBe(0);
  expect(developer.stdout).toContain("before-commit");
  expect(developer.stdout).not.toContain("security-harness-demo");
});

test("every group of tests runs in `make test` and in the required check", () => {
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as {
    scripts: Record<string, string>;
  };
  expect(pkg.scripts.test).toBe(
    "bun run test:scripts && bun run test:keep-it-cold && bun run test:rust",
  );
  const workflow = readFileSync(join(root, ".github/workflows/ci.yml"), "utf8");
  expect(workflow).toContain("bun run test:scripts && bun run test:keep-it-cold");
  for (const step of pkg.scripts["test:rust"].split(" && ").slice(1))
    expect(workflow).toContain(step);
  expect(pkg.scripts["test:scripts"]).toBe("bun test ./scripts/*/*.test.ts");
  expect(make("-n", "test-scripts").stdout.trim()).toBe("bun run test:scripts");
});

test("the tests before a commit follow what changed", () => {
  const suites = (...changed: string[]) =>
    [
      ...make("-n", "test-changed", `CHANGED=${changed.join(" ")}`).stdout.matchAll(
        /test:[\w-]+/gu,
      ),
    ].map(([suite]) => suite);
  const everything = ["test:scripts", "test:keep-it-cold", "test:rust"];
  expect(suites()).toEqual([]);
  expect(suites("README.md")).toEqual(["test:scripts"]);
  expect(suites("examples/keep-it-cold/web/brand.css")).toEqual(everything.slice(0, 2));
  for (const embedded of [
    "rust/crates/core/src/lib.rs",
    "docs/site/reference.json",
    ".claude/skills/tenkacloud-setup/SKILL.md",
  ])
    expect(suites(embedded)).toEqual(["test:scripts", "test:rust"]);
  expect(suites("package.json")).toEqual(everything);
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
      expect(result.stdout).toContain("bun run test:scripts");
    }
  }
});

test("the local host is built from the selected catalog, then started with only its own options", () => {
  expect(make("-n", "catalog-download").stdout).toContain(
    'catalog download "catalog-sources.json"',
  );
  expect(make("-n", "validate-problems").stdout).toContain("catalog validate");
  expect(make("-n", "catalog-prepare").stdout).toContain("catalog prepare");
  expect(make("-n", "build").stdout).toContain("tenkacloud-build -- interfaces");
  const steps = [
    'tenkacloud-build -- catalog download "mine.json"',
    "tenkacloud-build -- interfaces --summary",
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
