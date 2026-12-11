export const TIP_GAP_PX = 8;
export const VIEWPORT_MARGIN_PX = 8;

const clamp = (value, min, max) => Math.min(Math.max(value, min), Math.max(min, max));

export function placeTip(anchor, tip, viewport) {
  const belowTop = anchor.bottom + TIP_GAP_PX;
  const fitsBelow = belowTop + tip.height + VIEWPORT_MARGIN_PX <= viewport.height;
  const aboveTop = anchor.top - TIP_GAP_PX - tip.height;
  const centeredLeft = anchor.left + anchor.width / 2 - tip.width / 2;
  return {
    left: clamp(centeredLeft, VIEWPORT_MARGIN_PX, viewport.width - tip.width - VIEWPORT_MARGIN_PX),
    top: fitsBelow ? belowTop : Math.max(VIEWPORT_MARGIN_PX, aboveTop),
    placement: fitsBelow ? "below" : "above",
  };
}
