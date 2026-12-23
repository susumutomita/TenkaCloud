import { SOURCES } from "./episodes/sources.js?v=0d74c17a86";

// 実際の事件について、出典で確かめられたことだけを書く。確かめられなかった数字は書かない。
export const SEASON = {
  title: {
    ja: "シーズン1：約63億ドルの流出事件を理解する",
    en: "Season 1: understanding the $6.3 billion exchange theft",
  },
  checked: { ja: "2026年12月23日に確認", en: "checked on December 23, 2026" },
  facts: [
    {
      text: {
        ja: "2026年10月29日（UTC）、暗号資産取引所 Binance のホットウォレットから資産が流出しました。被害額は、発表元によって約63.4億〜64.3億ドルと幅があります。",
        en: "On October 29, 2026 (UTC), assets were taken from hot wallets of the crypto exchange Binance. Estimates of the loss range from about $6.34 billion to $6.43 billion, depending on who counted.",
      },
      sources: [SOURCES.bleepingInterview, SOURCES.trmTheft, SOURCES.ellipticLaundering],
    },
    {
      text: {
        ja: "FBI は、北朝鮮による「TraderTraitor」と呼ぶ活動の犯行だと発表しました。北朝鮮側は関与を否定したと報じられています。",
        en: "The FBI attributed the theft to North Korean activity it calls “TraderTraitor”. North Korea is reported to have denied responsibility.",
      },
      sources: [SOURCES.fbiBinance, SOURCES.recordDenial],
    },
    {
      text: {
        ja: "Binance の説明によると、入口は偽の採用面接でした。課題のコードを開いた社員の端末から侵入が広がり、社内の署名サービスが不正に使われました。",
        en: "According to Binance, it started with a fake job interview. The intrusion spread from the device of an employee who ran the coding assignment, and an internal signing service was misused.",
      },
      sources: [SOURCES.bleepingInterview, SOURCES.chainalysisInterview],
    },
    {
      text: {
        ja: "出金を止めても、チェーンの上に作られた許可は自動では無効にならず、流出が続きました。",
        en: "Suspending withdrawals did not cancel the authorizations already placed on-chain, so assets kept leaving.",
      },
      sources: [SOURCES.darkReading, SOURCES.bleepingInterview],
    },
    {
      text: {
        ja: "Bitcoin では、18,270 BTC が 1,000 BTC や 100 BTC の切りのよい額に分けられ始めました。TRM Labs はこれを peel chain と呼んでいます。",
        en: "On Bitcoin, 18,270 BTC began to be split into round pieces of 1,000 and 100 BTC. TRM Labs calls this a peel chain.",
      },
      sources: [SOURCES.trmTheft],
    },
    {
      text: {
        ja: "Tron では、1つの分配用ウォレットが 51時間で1,113回の送金をしました。Elliptic は、人ではなくプログラムによるものと見ています。",
        en: "On Tron, a single distribution wallet made 1,113 transfers in 51 hours. Elliptic concluded that software, not a person, was sending them.",
      },
      sources: [SOURCES.ellipticLaundering],
    },
    {
      text: {
        ja: "Elliptic がチェーン上で確認した凍結・差し押さえは約28.5億ドルで、その大半は、発行体が止められるステーブルコインでした。",
        en: "Elliptic verified about $2.85 billion as frozen or seized on-chain. Most of it was stablecoins, which their issuers can freeze.",
      },
      sources: [SOURCES.ellipticLaundering],
    },
  ],
  unconfirmed: {
    ja: "「約5万件に自動で分割された」という数字は、上の出典では確認できませんでした。この教材では使いません。",
    en: "We could not confirm in these sources the figure of “about 50,000 automated splits”, so this lab does not use it.",
  },
};
