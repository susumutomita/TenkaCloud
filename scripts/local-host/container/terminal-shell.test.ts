import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { CORE_SCHEMA, load, mergeTag } from "js-yaml";
import { type DockerDefinition, loadDockerCatalog } from "../docker-catalog";
import { terminalProblemIds } from "../tests/problem-tree";
import type { LocalComposeUnit } from "./container-runner";
import { spawnDeclaredTerminal } from "./terminal-shell";

const unit: LocalComposeUnit = {
  problemId: "terminal-lab",
  composePath: "/synthetic/private/compose.yml",
  composeProjectName: "owned-team-alpha",
  projectDirectory: "/synthetic/catalog/local",
  secretEnv: ["FLAG_SEED"],
};
const cli = { command: "docker", prefix: ["compose"], label: "docker compose" } as const;
const handlers = {
  onData: (_chunk: string) => undefined,
  onExit: (_code: number | null) => undefined,
};

test("every declared terminal exercise names a participant build target", () => {
  const root = fileURLToPath(new URL("../../../", import.meta.url));
  const definitions = loadDockerCatalog(root)
    .map((problem) => JSON.parse(problem.definition) as DockerDefinition)
    .filter((definition) => definition.problem.terminal);
  expect(definitions.map((definition) => definition.problem.problemId).sort()).toEqual(
    terminalProblemIds(root).sort(),
  );
  expect(definitions.length).toBeGreaterThan(0);
  for (const definition of definitions) {
    const config = load(definition.composeText, { schema: CORE_SCHEMA.withTags(mergeTag) }) as {
      services: Record<string, { build?: { target?: string } }>;
    };
    const name = definition.problem.terminal?.service ?? "";
    expect(config.services[name]?.build?.target).toBe("participant");
  }
});

test("terminal exec uses only owned coordinates, declared service and fixed shell", async () => {
  let authorizationChecks = 0;
  let observed: { command: string; args: readonly string[]; env: NodeJS.ProcessEnv } | undefined;
  await spawnDeclaredTerminal(
    unit,
    "participant",
    handlers,
    () => {
      authorizationChecks += 1;
    },
    {
      cli,
      pty: false,
      inspect: async (_command, args) => {
        expect(args.slice(-3)).toEqual(["config", "--format", "json"]);
        return { services: { participant: { build: { target: "participant" } } } };
      },
      spawn: (command, args, env) => {
        observed = { command, args, env };
        return { write: () => undefined, kill: () => undefined };
      },
    },
  );
  expect(authorizationChecks).toBe(3);
  expect(observed?.command).toBe("docker");
  expect(observed?.args).toEqual([
    "compose",
    "-f",
    unit.composePath,
    "-p",
    unit.composeProjectName,
    "--project-directory",
    unit.projectDirectory ?? "",
    "exec",
    "-T",
    "participant",
    "/bin/sh",
  ]);
  expect(observed?.env.FLAG_SEED).toBe("tenkacloud-local-exec");
  expect(observed?.env.AWS_SECRET_ACCESS_KEY).toBeUndefined();
});

test("terminal refuses missing/wrong participant stage and revocation during config inspection", async () => {
  let spawns = 0;
  const spawn = () => {
    spawns += 1;
    return { write: () => undefined, kill: () => undefined };
  };
  for (const services of [
    {},
    { participant: { build: { target: "grader" } } },
    { participant: { image: "some-image" } },
  ]) {
    await expect(
      spawnDeclaredTerminal(unit, "participant", handlers, () => undefined, {
        cli,
        inspect: async () => ({ services }),
        spawn,
      }),
    ).rejects.toThrow("participant target");
  }
  let allowed = true;
  await expect(
    spawnDeclaredTerminal(
      unit,
      "participant",
      handlers,
      () => {
        if (!allowed) throw new Error("revoked");
      },
      {
        cli,
        inspect: async () => {
          allowed = false;
          return { services: { participant: { build: { target: "participant" } } } };
        },
        spawn,
      },
    ),
  ).rejects.toThrow("revoked");
  expect(spawns).toBe(0);
});

test("interactive terminal pins verified container, detach key and fixed wrapper", async () => {
  const id = "a".repeat(64);
  let observed: readonly string[] = [];
  const shell = await spawnDeclaredTerminal(unit, "participant", handlers, () => undefined, {
    cli,
    pty: true,
    inspect: async (_command, args) => {
      if (args.includes("config"))
        return { services: { participant: { build: { target: "participant" } } } };
      if (args.includes("ps"))
        return [
          { ID: id, Project: unit.composeProjectName, Service: "participant", State: "running" },
        ];
      return [
        {
          Id: id,
          State: { Running: true },
          Config: {
            Labels: {
              "com.docker.compose.project": unit.composeProjectName,
              "com.docker.compose.service": "participant",
              "com.docker.compose.project.config_files": unit.composePath,
            },
          },
        },
      ];
    },
    spawn: (_command, args) => {
      observed = args;
      return { write: () => undefined, kill: () => undefined, resize: () => undefined };
    },
  });
  expect(observed.slice(0, 8)).toEqual([
    "exec",
    "--interactive",
    "--tty",
    "--detach-keys=ctrl-@",
    "-e",
    "TERM=xterm-256color",
    id,
    "/bin/sh",
  ]);
  expect(observed).not.toContain("-T");
  shell.kill();
  await expect(shell.closed).rejects.toThrow("identity was not confirmed");
});

for (const rows of [
  [],
  [{ ID: "a".repeat(64), State: "exited" }],
  [
    { ID: "b".repeat(64), State: "running" },
    { ID: "a".repeat(64), State: "dead" },
  ],
]) {
  test(`cleanup confirms stopped/absent pinned container with ${rows.length} Docker rows`, async () => {
    const { cleanupTerminal } = await import("./terminal-shell");
    const cleanup = cleanupTerminal(
      "a".repeat(64),
      "42",
      "12345",
      {},
      async () => {
        throw new Error("exec unavailable");
      },
      async () => (rows.length === 1 ? rows[0] : rows),
    );
    expect(await cleanup).toBeUndefined();
  });
}

test("cleanup preserves pinned coordinates and fails closed for live container or daemon error", async () => {
  const { cleanupTerminal } = await import("./terminal-shell");
  const id = "a".repeat(64);
  let args: readonly string[] = [];
  await cleanupTerminal(id, "42", "12345", {}, async (_command, values) => {
    args = values;
    return "";
  });
  expect(args.slice(0, 4)).toEqual(["exec", id, "/bin/sh", "-c"]);
  expect(args.slice(-3)).toEqual(["terminal-cleanup", "42", "12345"]);
  for (const query of [
    async () => [{ ID: id, State: "running" }],
    async () => {
      throw new Error("daemon unavailable");
    },
  ]) {
    await expect(
      cleanupTerminal(
        id,
        "42",
        "12345",
        {},
        async () => {
          throw new Error("exec failed");
        },
        query,
      ),
    ).rejects.toThrow();
  }
});
