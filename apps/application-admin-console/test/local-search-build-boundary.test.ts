// @vitest-environment node
import { gunzipSync } from "node:zlib";
import type { Plugin, PluginOption } from "vite";
import { expect, it, vi } from "vitest";
import cloud from "../vite.config";
import host from "../vite.host.config";

it("keeps local search imports and their oversized WASM out of cloud/demo builds", () => {
  const boundary = cloud.plugins?.find(
    (plugin: PluginOption) =>
      plugin &&
      typeof plugin === "object" &&
      "name" in plugin &&
      plugin.name === "cloud-purpose-search-boundary",
  ) as Plugin;
  expect(cloud.define?.__TENKACLOUD_LOCAL_HOST_BUILD__).toBe("false");
  expect(boundary.enforce).toBe("pre");
  expect(boundary.apply).toBe("build");
  if (typeof boundary.resolveId !== "function" || typeof boundary.load !== "function")
    throw new Error("Expected build hooks");
  const context = Object.create(null) as ThisParameterType<typeof boundary.resolveId>;
  const options = { isEntry: false, attributes: {} };
  const blocked = boundary.resolveId.call(
    context,
    "./SemanticProblemSearch",
    "/src/pages/event-create/EventCreateProblemsetSection.tsx",
    options,
  );
  expect(blocked).toBe("\0tenkacloud-purpose-search-not-local");
  expect(
    boundary.resolveId.call(
      context,
      "./ScrollableProblemList",
      "/src/pages/event-create/EventCreateProblemsetSection.tsx",
      options,
    ),
  ).toBeNull();
  expect(
    boundary.resolveId.call(context, "./SemanticProblemSearch", "/other.tsx", options),
  ).toBeNull();
  expect(boundary.load.call(context, String(blocked), {})).toContain(
    "requires the local host build",
  );
  expect(boundary.load.call(context, "/other.tsx", {})).toBeNull();
  expect(host.define?.__TENKACLOUD_LOCAL_HOST_BUILD__).toBe("true");
  expect(
    host.plugins?.some(
      (plugin: PluginOption) =>
        plugin && typeof plugin === "object" && "name" in plugin && plugin.name === boundary.name,
    ),
  ).toBe(false);
});

it("packs every WASM file of the local host build and leaves the other files alone", () => {
  const packed = host.plugins?.find(
    (plugin: PluginOption) =>
      plugin && typeof plugin === "object" && "name" in plugin && plugin.name === "packed-programs",
  ) as Plugin;
  if (typeof packed.generateBundle !== "function") throw new Error("Expected a build hook");
  const program = new Uint8Array(100_000);
  const bundle = {
    "assets/run.wasm": { type: "asset", source: program },
    "assets/style.css": { type: "asset", source: "a{}" },
    "assets/host.js": { type: "chunk", code: "" },
  };
  const emitFile = vi.fn();
  Reflect.apply(packed.generateBundle, { emitFile }, [{}, bundle, true]);
  expect(Object.keys(bundle)).toEqual(["assets/style.css", "assets/host.js"]);
  expect(emitFile).toHaveBeenCalledOnce();
  const [file] = emitFile.mock.calls[0];
  expect(file).toMatchObject({ type: "asset", fileName: "assets/run.wasm.gz" });
  expect(file.source.length).toBeLessThan(program.length);
  expect(new Uint8Array(gunzipSync(file.source))).toEqual(program);
});
