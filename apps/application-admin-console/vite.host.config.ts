import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { mergeConfig, type Plugin } from "vite";
import {
  assertHostingModule,
  narrowCatalog,
  publicMetadata,
} from "../../scripts/host-build/browser-metadata";
import baseConfig from "./vite.config";

// The host allowlist must sanitize raw metadata BEFORE the shared catalog projection.
const { plugins: basePlugins, ...baseOptions } = baseConfig;
// Keep the normal app's React, plugin-version and asset pipelines. Only this
// explicit entry, its build output and the local-host build constant differ: the entry is the
// normal console (`src/main.tsx`), which reads the host's same-origin API in this build only.
const localHostCatalogBoundary: Plugin = {
  name: "local-host-catalog-boundary",
  enforce: "pre",
  generateBundle() {
    for (const id of this.getModuleIds()) assertHostingModule(id);
  },
  transform(code: string, id: string) {
    return narrowCatalog(code, id) ?? publicMetadata(code, id);
  },
};

/**
 * Cloudflare takes no file of more than 25 MiB beside a Worker, and the program that runs the
 * language model is larger. `semantic-search.worker.ts` unpacks it.
 */
const packedPrograms: Plugin = {
  name: "packed-programs",
  generateBundle(_, bundle) {
    for (const [fileName, file] of Object.entries(bundle)) {
      if (file.type !== "asset" || !fileName.endsWith(".wasm")) continue;
      Reflect.deleteProperty(bundle, fileName);
      const source = gzipSync(file.source, { level: 9 });
      this.emitFile({ type: "asset", fileName: `${fileName}.gz`, source });
    }
  },
};

export default mergeConfig(baseOptions, {
  publicDir: false,
  // A private build constant, not a VITE_* variable: an exported environment variable cannot
  // switch a cloud build into local-host mode (src/local-host-build.ts).
  define: { __TENKACLOUD_LOCAL_HOST_BUILD__: "true" },
  plugins: [
    localHostCatalogBoundary,
    packedPrograms,
    ...(basePlugins ?? []).filter(
      (plugin) => !plugin || !("name" in plugin) || plugin.name !== "cloud-purpose-search-boundary",
    ),
  ],
  build: {
    outDir: fileURLToPath(
      new URL("../../.tenkacloud/host-build/application-admin-console", import.meta.url),
    ),
    emptyOutDir: true,
    sourcemap: false,
    // Whoever passes the executable on has to pass these on as well (package-executable.ts).
    license: { fileName: "third-party-licenses.json" },
    rollupOptions: { input: fileURLToPath(new URL("./host.html", import.meta.url)) },
  },
});
