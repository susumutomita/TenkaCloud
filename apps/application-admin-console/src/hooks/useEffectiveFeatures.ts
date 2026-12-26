import { useEffect, useState } from "react";
import { useApiClient } from "../api/client";
import type { AppConfig } from "../config";
import type { AppFeatures } from "../features";
import { FEATURE_REGISTRY } from "../features";

/**
 * Issue #2231: layers the feature flags this host keeps (`GET /feature-flags`, #2265/#2267 —
 * readable by any organizer) on top of `config.features`, which `loadConfig()` resolved from the
 * registry and what the host said before anybody signed in. A key the API does not mention keeps
 * its value.
 *
 * Fails OPEN, not closed: flags gate optional UI (a tab, a panel), not a security
 * boundary — the backend independently re-checks anything security-relevant on
 * every mutating call. A network error simply leaves `config.features` as it was.
 */
export function useEffectiveFeatures(config: AppConfig): AppFeatures | undefined {
  const apiClient = useApiClient(config);
  const [features, setFeatures] = useState(config.features);

  useEffect(() => {
    // The demo has no flag store.
    if (!apiClient || config.mode === "demo") return;
    let cancelled = false;
    apiClient
      .get<{ flags: Readonly<Record<string, unknown>> }>("/feature-flags")
      .then((res) => {
        if (cancelled) return;
        // `prev` is the current effective features (seeded from config.features at mount,
        // then layered on each successful fetch) — folding on it rather than re-reading
        // config.features keeps that value out of the dependency list without ever losing
        // the value of a key the API response doesn't mention.
        setFeatures((prev) => mergeApiFlags(prev, res.flags));
      })
      .catch(() => {
        // Fail-open: keep `config.features` (see docblock above).
      });
    return () => {
      cancelled = true;
    };
  }, [apiClient, config.mode]);

  return features;
}

/**
 * Layer API-sourced boolean overrides onto an already-resolved `AppFeatures` map.
 * Only registry keys with a boolean API value are overridden (unknown keys / non-boolean
 * values are ignored, same robustness contract as `resolveFeatureFlags` in web-kit); a
 * key absent from `apiFlags` keeps `base`'s value untouched.
 */
function mergeApiFlags(
  base: AppFeatures | undefined,
  apiFlags: Readonly<Record<string, unknown>>,
): AppFeatures | undefined {
  if (!base) return base;
  const merged = { ...base };
  for (const key of Object.keys(FEATURE_REGISTRY) as (keyof AppFeatures)[]) {
    const override = apiFlags[key as string];
    if (typeof override === "boolean") merged[key] = override;
  }
  return merged;
}
