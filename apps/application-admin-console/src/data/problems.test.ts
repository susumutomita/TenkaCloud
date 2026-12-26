/**
 * [Issue #2086] Characterization tests for the application admin console's build-time
 * catalog projection: the pure transforms that turn a `metadata.json` shape into the
 * catalog's `ProblemDetail` / runtime-gating / provider-label views.
 *
 * Only the pure functions are exercised (no `import.meta.glob` content is
 * asserted), so the characterization is deterministic and independent of which
 * problems happen to be checked out in the `problems/` submodule.
 */

import { describe, expect, it } from "vitest";
import {
  composeCatalog,
  enabledNonAwsProviders,
  isExecutableProblemRuntime,
  isLocalOnlyProblemRuntime,
  isProviderSelectable,
  metadataToDetail,
  NON_AWS_SELECTABLE_PROVIDERS,
  PROVIDER_LABEL,
  type ProblemDetail,
  type ProblemMetadata,
} from "./problems";

function metadata(over: Partial<ProblemMetadata> = {}): ProblemMetadata {
  return {
    id: "sample-problem",
    name: "Sample Problem",
    category: "Challenge",
    status: "ready",
    difficulty: 3,
    estimatedDuration: "30m",
    shortDescription: "short",
    description: "long description",
    tags: ["tag-a", "tag-b"],
    exposedPorts: [{ port: 8080, name: "http" }],
    learningGoals: ["goal-1"],
    cfnTemplate: "template.yaml",
    ...over,
  };
}

describe("metadataToDetail (#2086 build-time catalog projection)", () => {
  it("should map core metadata fields into a ProblemDetail", () => {
    const detail = metadataToDetail(metadata());
    expect(detail).toMatchObject({
      id: "sample-problem",
      name: "Sample Problem",
      category: "Challenge",
      status: "ready",
      difficulty: 3,
      estimatedDuration: "30m",
      shortDescription: "short",
      description: "long description",
      tags: ["tag-a", "tag-b"],
      exposedPorts: [{ port: 8080, name: "http" }],
      learningGoals: ["goal-1"],
    });
  });

  it("should default the runtime to aws/cloudformation when none is declared", () => {
    expect(metadataToDetail(metadata()).runtime).toEqual({
      provider: "aws",
      engine: "cloudformation",
    });
  });

  it("should project a declared multi-cloud runtime", () => {
    const detail = metadataToDetail(
      metadata({ runtime: { provider: "gcp", engine: "infra-manager" } }),
    );
    expect(detail.runtime).toEqual({ provider: "gcp", engine: "infra-manager" });
  });

  it("should include optional region and scoring facets only when declared", () => {
    const withFacets = metadataToDetail(
      metadata({
        defaultRegion: "ap-northeast-1",
        supportedRegions: ["ap-northeast-1", "us-east-1"],
        scoring: { kind: "flag" },
      }),
    );
    expect(withFacets.defaultRegion).toBe("ap-northeast-1");
    expect(withFacets.supportedRegions).toEqual(["ap-northeast-1", "us-east-1"]);
    expect(withFacets.scoringKind).toBe("flag");

    const withoutFacets = metadataToDetail(metadata());
    expect(withoutFacets.defaultRegion).toBeUndefined();
    expect(withoutFacets.supportedRegions).toBeUndefined();
    expect(withoutFacets.scoringKind).toBeUndefined();
  });

  it("should omit an empty supportedRegions array", () => {
    expect(metadataToDetail(metadata({ supportedRegions: [] })).supportedRegions).toBeUndefined();
  });

  it("should omit costEstimate when no template YAML is provided", () => {
    expect(metadataToDetail(metadata()).costEstimate).toBeUndefined();
  });
});

describe("isExecutableProblemRuntime (#2086)", () => {
  it("should treat only aws/cloudformation as executable", () => {
    expect(isExecutableProblemRuntime({ provider: "aws", engine: "cloudformation" })).toBe(true);
  });

  it("should treat reserved provider/engine pairs as not executable", () => {
    expect(isExecutableProblemRuntime({ provider: "gcp", engine: "infra-manager" })).toBe(false);
    expect(isExecutableProblemRuntime({ provider: "azure", engine: "bicep" })).toBe(false);
    expect(isExecutableProblemRuntime({ provider: "sakura", engine: "apprun" })).toBe(false);
    expect(isExecutableProblemRuntime({ provider: "aws", engine: "cdk" })).toBe(false);
  });
});

describe("isLocalOnlyProblemRuntime (#2168)", () => {
  it("should treat a docker/compose runtime as local-only", () => {
    expect(isLocalOnlyProblemRuntime({ provider: "docker", engine: "compose" })).toBe(true);
  });

  it("should not treat cloud (executable or reserved) runtimes as local-only", () => {
    expect(isLocalOnlyProblemRuntime({ provider: "aws", engine: "cloudformation" })).toBe(false);
    expect(isLocalOnlyProblemRuntime({ provider: "sakura", engine: "apprun" })).toBe(false);
    expect(isLocalOnlyProblemRuntime({ provider: "azure", engine: "bicep" })).toBe(false);
    expect(isLocalOnlyProblemRuntime({ provider: "gcp", engine: "infra-manager" })).toBe(false);
  });

  it("should not treat an unknown (typo) runtime as local-only", () => {
    expect(isLocalOnlyProblemRuntime({ provider: "docker", engine: "swarm" })).toBe(false);
    expect(isLocalOnlyProblemRuntime({ provider: "podman", engine: "compose" })).toBe(false);
  });
});

describe("NON_AWS_SELECTABLE_PROVIDERS / enabledNonAwsProviders (#2167, tightened by #2757)", () => {
  it("should list only the non-AWS providers that are actually executable", () => {
    // azure/bicep and gcp/infra-manager are adapter-wired previews (executable: false);
    // only sakura/apprun is executable today. See packages/problem-runtime/src/capabilities.ts.
    expect([...NON_AWS_SELECTABLE_PROVIDERS].sort()).toEqual(["sakura"]);
  });

  it("should enable only the executable non-AWS providers when the flag is on", () => {
    const enabled = enabledNonAwsProviders(true);
    expect(enabled.has("sakura")).toBe(true);
    expect(enabled.has("azure")).toBe(false);
    expect(enabled.has("gcp")).toBe(false);
  });

  it("should enable no providers when the flag is off", () => {
    expect(enabledNonAwsProviders(false).size).toBe(0);
  });
});

describe("isProviderSelectable (#2167, tightened by #2757)", () => {
  it("should always allow aws/cloudformation regardless of enabled set", () => {
    expect(isProviderSelectable({ provider: "aws", engine: "cloudformation" }, new Set())).toBe(
      true,
    );
  });

  it("should allow an executable reserved runtime only when its provider is enabled", () => {
    const runtime = { provider: "sakura", engine: "apprun" };
    expect(isProviderSelectable(runtime, new Set())).toBe(false);
    expect(isProviderSelectable(runtime, new Set(["sakura"]))).toBe(true);
  });

  it("should reject an unknown engine even when the provider is enabled", () => {
    expect(isProviderSelectable({ provider: "gcp", engine: "cdktf" }, new Set(["gcp"]))).toBe(
      false,
    );
  });

  it("should reject an adapter-wired-but-not-executable runtime even when enabled (#2757 regression)", () => {
    // azure/bicep and gcp/infra-manager both ship adapter wiring (adapterWired: true)
    // but are not executable yet. Enabling the provider must not resurrect the old
    // adapterWired-gated selectability — guards against reintroducing that predicate.
    expect(isProviderSelectable({ provider: "azure", engine: "bicep" }, new Set(["azure"]))).toBe(
      false,
    );
    expect(
      isProviderSelectable({ provider: "gcp", engine: "infra-manager" }, new Set(["gcp"])),
    ).toBe(false);
  });
});

describe("PROVIDER_LABEL (#2086)", () => {
  it("should map the four known providers to brand labels", () => {
    expect(PROVIDER_LABEL.aws).toBe("AWS");
    expect(PROVIDER_LABEL.gcp).toBe("Google Cloud");
    expect(PROVIDER_LABEL.azure).toBe("Azure");
    expect(PROVIDER_LABEL.sakura).toBe("Sakura Cloud");
  });

  it("should leave an unknown provider unlabeled (caller falls back to the raw value)", () => {
    expect(PROVIDER_LABEL.oracle).toBeUndefined();
  });
});

describe("composeCatalog", () => {
  const detail = (id: string, provider = "aws", engine = "cloudformation"): ProblemDetail =>
    metadataToDetail(metadata({ id, runtime: { provider, engine } }));

  it("should sort by id for a stable display order", () => {
    const catalog = composeCatalog([detail("m"), detail("z"), detail("a")], false);
    expect(catalog.map((p) => p.id)).toEqual(["a", "m", "z"]);
  });

  it("should list a problem that only runs on the host's machine only in the host's build", () => {
    const problems = [detail("cloud-aws"), detail("local-ctf", "docker", "compose")];
    expect(composeCatalog(problems, false).map((p) => p.id)).toEqual(["cloud-aws"]);
    expect(composeCatalog(problems, true).map((p) => p.id)).toEqual(["cloud-aws", "local-ctf"]);
  });

  it("should keep reserved (planned-provider) problems in the catalog (not local-only)", () => {
    const catalog = composeCatalog(
      [
        detail("aws-p"),
        detail("sakura-p", "sakura", "apprun"),
        detail("azure-p", "azure", "bicep"),
        detail("gcp-p", "gcp", "infra-manager"),
      ],
      false,
    );
    expect(catalog.map((p) => p.id)).toEqual(["aws-p", "azure-p", "gcp-p", "sakura-p"]);
  });

  it("should refuse two problems with the same id", () => {
    expect(() => composeCatalog([detail("dup"), detail("dup")], true)).toThrow(/'dup'/u);
  });
});
