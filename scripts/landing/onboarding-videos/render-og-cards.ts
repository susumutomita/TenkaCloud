import { join, resolve } from "node:path";
import { chromium } from "playwright-core";
import { COPY } from "../../../landing/stop-the-leak/copy.js";
import { createExerciseServer } from "../../../landing/stop-the-leak/exercise-server.js";

/**
 * Draw the 1200 x 630 link preview images. The record on the right is what the exercise server
 * really returns for the changed number, so the card never shows something the page does not.
 * Usage: bun render-og-cards.ts <landing directory>
 */
const LOCALES = ["ja", "en", "es"] as const;
type Locale = (typeof LOCALES)[number];
interface Card {
  locale: Locale;
  file: string;
  headline: string;
  sub: string;
}

const EXERCISE: Record<Locale, Omit<Card, "locale" | "file">> = {
  ja: {
    headline: "番号を変えたら、\n他人の住所が見えた。",
    sub: "止められますか？ ブラウザーだけで試せます。",
  },
  en: {
    headline: "I changed one number and got a stranger’s address.",
    sub: "Can you stop the leak? Runs in your browser. No signup.",
  },
  es: {
    headline: "Cambié un número y vi la dirección de otra persona.",
    sub: "¿Puedes detener la fuga? En tu navegador, sin registrarte.",
  },
};
const cards: Card[] = [
  ...LOCALES.map((locale) => ({
    locale,
    file: `assets/stop-the-leak/og.${locale}.png`,
    ...EXERCISE[locale],
  })),
  {
    locale: "en",
    file: "assets/og-image.en.png",
    headline: "Practice the incident before it pages you.",
    sub: "Open-source, self-hosted cloud drills and CTFs. Apache 2.0.",
  },
];

const STYLE = `
  *{box-sizing:border-box;margin:0}
  body{width:1200px;height:630px;display:grid;grid-template-columns:600px 480px;gap:40px;
    align-items:center;padding:0 40px;color:#fff;background:#1c1d20;
    font-family:"Inter","Noto Sans JP","Noto Sans CJK JP",sans-serif}
  .brand{font-size:28px;font-weight:800;letter-spacing:-.03em}
  h1{margin-top:34px;font-size:60px;font-weight:800;line-height:1.14;letter-spacing:-.04em;
    white-space:pre-line;text-wrap:balance}
  h1:lang(ja){font-size:54px;line-height:1.3}
  .sub{margin-top:30px;font-size:25px;line-height:1.45;color:#cfd2d6;text-wrap:balance}
  .answer{padding:32px 30px;color:#1b1c20;background:#fff}
  .request{font:20px "JetBrains Mono",monospace}
  .status{margin-top:12px;font-size:23px;font-weight:700}
  .record{margin-top:20px;padding:18px 20px;border:1px solid #d9dee8;border-left:8px solid #a3211b}
  dt{margin-top:10px;font-size:17px;color:#566171}
  dd{margin:2px 0 0;font-size:22px;font-weight:600;line-height:1.35}
  .sight{margin-top:20px;padding:16px 18px;color:#a3211b;background:#fdf0ee;font-size:21px;
    font-weight:700;line-height:1.4}`;

const [landingArgument] = process.argv.slice(2);
if (!landingArgument) throw new Error("Usage: bun render-og-cards.ts <landing directory>");
const landing = resolve(landingArgument);
const executablePath = process.env.HOST_E2E_CHROMIUM;
const browser = await chromium.launch(executablePath ? { executablePath } : {});
try {
  const page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
  for (const { locale, file, headline, sub } of cards) {
    const copy = COPY[locale];
    const answer = createExerciseServer(locale).handle("read", { target: "other" });
    if (answer.status !== 200) throw new Error("The untouched exercise must leak the record");
    await page.setContent(
      `<!doctype html><html lang="${locale}"><style>${STYLE}</style><div><p class="brand">TenkaCloud</p><h1></h1><p class="sub"></p></div><div class="answer"><p class="request"></p><p class="status"></p><dl class="record"></dl><p class="sight"></p></div></html>`,
    );
    await page.evaluate(
      ({ text, fields }) => {
        for (const [selector, value] of Object.entries(text)) {
          const node = document.querySelector(selector);
          if (node) node.textContent = value;
        }
        for (const [label, value] of fields) {
          const [term, detail] = [document.createElement("dt"), document.createElement("dd")];
          term.textContent = label;
          detail.textContent = value;
          document.querySelector("dl")?.append(term, detail);
        }
      },
      {
        text: {
          h1: headline,
          ".sub": sub,
          ".request": `${answer.request.slice(0, 24)}…`,
          ".status": copy.status[200],
          ".sight": copy.seen.other200,
        },
        fields: (["name", "address", "contact"] as const).map((key): [string, string] => [
          copy.fields[key],
          answer.body[key],
        ]),
      },
    );
    if (await page.evaluate(() => document.documentElement.scrollHeight > innerHeight))
      throw new Error(`${file} does not fit`);
    await page.screenshot({ path: join(landing, file) });
    console.log(file);
  }
} finally {
  await browser.close();
}
