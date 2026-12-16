// Readbacks are supplied by the local Simulator. This is not a leaderboard or an
// authorization boundary: a browser participant controls their own game instance.
export function practiceProgress(evidence) {
  const s = evidence ?? {};
  const revision = s.deployedRevision;
  const app =
    typeof revision === "string" &&
    /^[A-Za-z0-9_-]{1,128}$/.test(revision) &&
    s.handler?.revision === revision &&
    s.handler?.telemetryForwarded === true &&
    s.handler?.inventorySearch === true;
  const storage = s.storage?.publicAccessBlocked === true;
  const permissions = s.permissions?.incidentKeyInactive === true;
  const service =
    app &&
    storage &&
    permissions &&
    s.handler?.setpointC === 4 &&
    s.handler?.sampleForwarded === true &&
    s.handler?.readyForKitchenService === true;
  return {
    app,
    storage,
    permissions,
    service,
  };
}


// Test the saved handler against more than one normal measurement, plus one
// schema rejection. This is game progression, not authorization.
export async function assessRecoveryHandler(snapshot, run) {
  const reports = [];
  for (const sampleC of [4, 6]) {
    reports.push(await run(snapshot, { operation: "read-temperature", sampleC }));
  }
  const rejected = await run(snapshot, { operation: "read-temperature" });
  const inventory = await run(snapshot, { operation: "search-inventory", name: "Chef's special" });
  if ([...reports, rejected, inventory].some((report) => report.revision !== snapshot.RevisionId)) {
    throw new Error("Revision changed");
  }
  const [first, second] = reports.map((report) => report.outcome);
  const reject = rejected.outcome;
  const forwards = (result, sample) =>
    result?.ok === true && result.setpointC === 4 && result.simulatedSampleC === sample;
  const success =
    forwards(first, 4) &&
    forwards(second, 6) &&
    reject?.ok === false &&
    !Object.hasOwn(reject, "simulatedSampleC");
  return {
    revision: snapshot.RevisionId,
    outcome: first,
    telemetryForwarded: success,
    inventorySearch: inventory.outcome?.ok === true &&
      inventory.outcome.item?.name === "Chef's special" &&
      inventory.outcome.item.quantity === 3,
    readyForKitchenService: success &&
      first.readyForKitchenService === true && second.readyForKitchenService === true,
  };
}

async function readOrNull(read) {
  try {
    return await read();
  } catch {
    return null;
  }
}

export async function readVerifiedRecovery(readSnapshot, readDefense, run) {
  let latest;
  for (let attempt = 0; attempt < 2; attempt++) {
    const snapshot = await readOrNull(readSnapshot);
    const proof = snapshot === null ? null : await readOrNull(() => assessRecoveryHandler(snapshot, run));
    // Always read policy state, even if the separate Lambda runtime cannot
    // answer. Read after invocation so completed saves are not hidden.
    const defense = (await readOrNull(readDefense)) ?? {};
    const current = await readOrNull(readSnapshot);
    latest = { current, proof: null, defense };
    if (!snapshot || !current) return latest;
    if (snapshot.RevisionId !== current.RevisionId || snapshot.Setpoint !== current.Setpoint ||
        snapshot.Mode !== current.Mode) continue;
    return { current, proof, defense };
  }
  return latest;
}

export function practiceVerdict({ current, proof, defense }) {
  const sample = proof?.outcome?.simulatedSampleC;
  const state = practiceProgress({
    ...defense,
    deployedRevision: current?.RevisionId,
    handler: proof && {
      revision: proof.revision,
      telemetryForwarded: proof.telemetryForwarded,
      inventorySearch: proof.inventorySearch,
      setpointC: proof.outcome?.setpointC,
      sampleForwarded: proof.telemetryForwarded,
      readyForKitchenService: proof.readyForKitchenService,
    },
  });
  const known = {
    app: Boolean(current && proof),
    storage: typeof defense.storage?.publicAccessBlocked === "boolean",
    permissions: typeof defense.permissions?.incidentKeyInactive === "boolean",
  };
  const progress = {
    app: known.app ? state.app : null,
    storage: known.storage ? state.storage : null,
    permissions: known.permissions ? state.permissions : null,
    service: known.app && known.storage && known.permissions ? state.service : null,
  };
  return {
    progress,
    target: current?.Setpoint === "4" || current?.Setpoint === "70" ? Number(current.Setpoint) : null,
    sample,
  };
}
