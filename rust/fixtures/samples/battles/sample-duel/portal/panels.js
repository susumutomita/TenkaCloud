// The finished script of the panels: one function per place, as every catalog has it.
const text = (element, value) => {
  element.textContent = value;
};

export const StatusPanel = (element, client, failed) => {
  const board = document.createElement("p");
  const take = document.createElement("button");
  const refresh = async () => {
    const { projection } = await client.getProjection();
    const free = projection.coins.find((coin) => !coin.mine);
    text(board, `Phase: ${projection.phase}, points: ${projection.points}`);
    text(take, projection.phase === "waiting" ? "Ready" : "Take a coin");
    take.onclick = async () => {
      const operation =
        projection.phase === "waiting" ? { kind: "ready" } : { kind: "take", coin: free.id };
      await client.submitOp(operation);
      await refresh();
    };
  };
  element.append(board, take);
  refresh().catch((error) => failed(String(error)));
  return { show: () => {}, unmount: () => element.replaceChildren() };
};
