import { readFileSync } from "node:fs";
import { join } from "node:path";

interface RuntimeConfigDeployment {
  Properties: {
    SourceObjectKeys: [string];
    SourceMarkers: [Record<string, unknown>];
    SourceMarkersConfig: [{ jsonEscape?: boolean }];
  };
}

/**
 * `runtime-config.json` as the BucketDeployment handler writes it: every deploy-time value is
 * JSON-escaped and put inside the quotes that the synthesized file already has.
 */
export function deployedRuntimeConfig(
  outdir: string,
  deployment: RuntimeConfigDeployment,
): Record<string, unknown> {
  const [source] = deployment.Properties.SourceObjectKeys;
  const [markers] = deployment.Properties.SourceMarkers;
  const [encoding] = deployment.Properties.SourceMarkersConfig;
  if (encoding.jsonEscape !== true)
    throw new Error("runtime-config.json must be deployed with JSON escaping");
  let json = readFileSync(
    join(outdir, `asset.${source.replace(/\.zip$/u, "")}`, "runtime-config.json"),
    "utf8",
  );
  for (const marker of Object.keys(markers)) json = json.replaceAll(marker, "synthetic-cfn-token");
  return JSON.parse(json) as Record<string, unknown>;
}
