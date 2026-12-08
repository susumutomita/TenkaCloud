import { deliveriesFor, TICK_MS } from "./engine.js";
import { foodHot, menuFor, ORDER_MARGIN, PORTIONS as TRAY } from "./menu.js";

export function kitchenView(s) {
  const foods = menuFor(s).map((x) => {
    const b = s.food[x.id];
    const warming = b.stock >= TRAY && foodHot(s, x);
    return {
      ...x,
      ...b,
      warming,
      seconds: warming ? Math.ceil(((x.ticks - (b.stress % x.ticks)) * TICK_MS) / 1000) : 0,
    };
  });
  const danger = foods.filter((x) => x.warming).sort((a, b) => a.seconds - b.seconds)[0];
  return {
    stock: Math.floor(s.stock / TRAY),
    served: Math.floor(s.served / TRAY),
    wasted: Math.floor(s.lost / TRAY),
    missed: Math.floor(s.missed / TRAY),
    foods,
    danger,
    supplier: s.lost >= TRAY,
    blocked: s.orderBlock ?? "",
  };
}

// A fictional narrative of business consequences, derived from real exercise outcomes.
export function serviceUpdates(s) {
  const items = [];
  if (s.lost >= TRAY)
    items.push({ who: "厨房", text: "廃棄が出ました。出せる寿司とデザートを確認します。" });
  if (s.missed >= TRAY)
    items.push({
      who: "お客様の投稿（模擬）",
      text: "楽しみにしてた寿司のコース、店に着いてから一部出せないと言われた。",
    });
  if (s.missed >= 2 * TRAY)
    items.push({
      who: "SNSで拡散（模擬）",
      text: "別のお客さんも注文が取り消されたと投稿。店のアカウントに「ほかの予約は大丈夫？」と問い合わせ。",
    });
  if (s.missed >= 3 * TRAY)
    items.push({
      who: "店長",
      text: "欠品と予約の取消が続いています。頼める料理を絞って、状況を案内してください。",
    });
  return items;
}

export function lunchLoss(s) {
  const disposal = menuFor(s).reduce(
    (amount, item) => amount + s.food[item.id].lost * item.cost,
    0,
  );
  const cancelledMargin = s.missed * ORDER_MARGIN;
  return { disposal, cancelledMargin, total: disposal + cancelledMargin };
}

const maxLossFor = (s) =>
  menuFor(s).reduce((sum, food) => sum + food.stock * food.cost, 0) +
  deliveriesFor(s).length * TRAY * ORDER_MARGIN;
export const MAX_LOSS = maxLossFor({ twoRounds: true });

export function kitchenHud(s) {
  const k = kitchenView(s),
    { total } = lunchLoss(s),
    maxLoss = s.twoRounds ? MAX_LOSS : maxLossFor(s);
  return {
    total,
    maxLoss,
    wallet: Array.from({ length: 8 }, (_, i) =>
      Math.max(0, Math.min(1, (1 - total / maxLoss) * 8 - i)),
    ),
    rows: k.foods.map((food, i) => ({
      ...food,
      slots: Array.from({ length: menuFor(s)[i].stock / TRAY }, (_, i) => {
        if (i < food.lost / TRAY) return "waste";
        return i >= (food.lost + food.stock) / TRAY ? "served" : "stock";
      }),
    })),
    missed: s.missed,
    supplier: k.supplier,
    mentions: serviceUpdates(s).length,
  };
}
