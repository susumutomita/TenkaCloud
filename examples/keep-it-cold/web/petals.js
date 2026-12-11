import { petalPieces } from "./petal-pieces.js";

const PETAL_LIFETIME_MS = 7000;

export function showPetals(host) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const layer = document.createElement("div");
  layer.className = "petal-layer";
  layer.setAttribute("aria-hidden", "true");
  for (const piece of petalPieces(Math.random)) {
    const petal = document.createElement("span");
    petal.className = "petal";
    petal.style.cssText = [
      `left:${piece.leftPercent}%`,
      `width:${piece.sizePx}px`,
      `height:${Math.round(piece.sizePx * 0.7)}px`,
      `background:${piece.color}`,
      `animation-delay:${piece.delayS}s`,
      `animation-duration:${piece.fallS}s`,
      `--drift:${piece.driftVw}vw`,
      `--spin:${piece.spinDeg}deg`,
    ].join(";");
    layer.append(petal);
  }
  // A modal dialog is in the top layer, so the petals must live inside it to fall in front.
  host.append(layer);
  setTimeout(() => layer.remove(), PETAL_LIFETIME_MS);
}
