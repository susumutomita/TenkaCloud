// Fast, fictional game thresholds, not real food safety limits or market prices.
export const MENU = [
  {
    id: "ice",
    name: "アイスクリーム",
    icon: "🍨",
    damage: "溶けて提供中止",
    zone: "freezer",
    threshold: -12,
    ticks: 4,
    stock: 9,
    cost: 450,
  },
  {
    id: "tuna",
    name: "大間のマグロ",
    icon: "🍣",
    damage: "寿司ネタを廃棄",
    zone: "fridge",
    threshold: 8,
    ticks: 8,
    stock: 9,
    cost: 2800,
  },
  {
    id: "choc",
    name: "チョコレート",
    icon: "🍫",
    damage: "溶けて提供中止",
    zone: "fridge",
    threshold: 26,
    ticks: 6,
    stock: 6,
    cost: 600,
  },
];
const browserLossTicks = { ice: 14, tuna: 27, choc: 21 };
const BROWSER_MENU = [
  ...MENU.map((item) => ({ ...item, ticks: browserLossTicks[item.id] })),
  {
    id: "gratin",
    name: "グラタン",
    icon: "🥘",
    damage: "提供分を廃棄",
    zone: "fridge",
    threshold: 18,
    ticks: 43,
    stock: 6,
    cost: 800,
  },
];
export const menuFor = ({ twoRounds } = {}) => (twoRounds ? BROWSER_MENU : MENU);
export const PORTIONS = 3;
export const MENU_PRICE = 6500;
export const ORDER_MARGIN = 2500;
export const freshFood = (menu = MENU) =>
  Object.fromEntries(menu.map((x) => [x.id, { stock: x.stock, lost: 0, served: 0, stress: 0 }]));
export function foodHot(s, item) {
  return (item.zone === "freezer" ? s.freezer : s.temp) > item.threshold;
}
