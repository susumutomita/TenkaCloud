// A handler that follows the behavior described in guest/seed/controller.py,
// written differently, plus a stand-in for the Python runtime that calls it.
const stock = new Map([["大間のマグロ", 12], ["Chef's special", 3], ["アイスクリーム", 8]]);
const refuse = (status) => ({ ok: false, status });

export function safeHandler(event, { Setpoint, Mode }) {
  if (event.operation === "search-inventory") {
    if (typeof event.name !== "string" || event.name.length < 1 || event.name.length > 80) return refuse("name");
    const quantity = stock.get(event.name);
    return { ok: true, item: quantity === undefined ? null : { name: event.name, quantity } };
  }
  if (event.operation !== "read-temperature") return refuse("operation");
  if (!Number.isInteger(event.sampleC) || event.sampleC < 0 || event.sampleC > 8) return refuse("sample");
  if (Setpoint !== "4") return refuse("setpoint");
  return { ok: true, setpointC: 4, simulatedSampleC: event.sampleC, readyForKitchenService: Mode === "kitchen-service" };
}

export const runCases = (handler = safeHandler) => async (snapshot, cases) => ({
  revision: snapshot.RevisionId,
  results: cases.map(({ event, Setpoint = snapshot.Setpoint, Mode = snapshot.Mode }) => {
    try {
      return { outcome: handler(event, { Setpoint, Mode }), log: "" };
    } catch (error) {
      return { error: { type: error.name, message: error.message }, log: "" };
    }
  }),
});
