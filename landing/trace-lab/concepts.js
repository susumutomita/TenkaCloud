// 知識マップ。requires は「先に知っておくと分かるもの」。輪にならないことをテストが確かめる。
// 話ごとの「済み・今回・次」は、エピソードの teaches から計算する。
export const CONCEPTS = [
  {
    id: "transaction",
    requires: [],
    title: { ja: "取引とアドレス", en: "Transactions and addresses" },
    summary: {
      ja: "送金の記録は誰でも読める。ただし、アドレスに持ち主の名前は書かれていない。",
      en: "Anyone can read the record of a transfer, but no owner’s name is attached to an address.",
    },
  },
  {
    id: "change",
    requires: ["transaction"],
    title: { ja: "お釣りの見分け方", en: "Spotting change" },
    summary: {
      ja: "Bitcoin 型では、余りが新しい出力として戻る。金額・形式・使われ方から推定する。",
      en: "On Bitcoin-type chains the remainder returns as a new output. Infer it from amount, format and past use.",
    },
  },
  {
    id: "token",
    requires: ["transaction"],
    title: { ja: "トークンとイベント", en: "Tokens and events" },
    summary: {
      ja: "TRC-20 などのトークンは、コントラクトの中の残高表。動きはイベントとして残る。",
      en: "A token such as TRC-20 is a balance table inside a contract. Its movements are recorded as events.",
    },
  },
  {
    id: "peeling",
    requires: ["change"],
    title: { ja: "peeling chain", en: "Peeling chains" },
    summary: {
      ja: "少しずつはがして送り、残りを新しいアドレスへ移す動き。お釣りをたどると残りに着く。",
      en: "Small pieces are peeled off while the rest moves to fresh addresses. Following the change leads to what is left.",
    },
  },
  {
    id: "allowance",
    requires: ["token"],
    title: { ja: "残り続ける許可", en: "Permissions that remain" },
    summary: {
      ja: "approve で渡した許可は、出金画面を止めても消えない。残りの上限はログから計算できる。",
      en: "A permission granted with approve survives a paused withdrawal page. Its remaining limit can be computed from the log.",
    },
  },
  {
    id: "fan-out",
    requires: ["token"],
    title: { ja: "自動の分割", en: "Automated fan-out" },
    summary: {
      ja: "1つのアドレスから多くのアドレスへ、そろった間隔で分ける動き。",
      en: "One address pays many others at even intervals.",
    },
  },
  {
    id: "infrastructure",
    requires: [],
    title: { ja: "侵入の足あと", en: "Traces of the intrusion" },
    summary: {
      ja: "通信先・プログラム名・トークンの使われ方から侵入の道すじを組み立て、ATT&CK の技法名で共有する。",
      en: "Rebuild the intrusion from domains, program names and token use, then share it using ATT&CK technique names.",
    },
  },
  {
    id: "clustering",
    requires: ["peeling", "fan-out"],
    title: { ja: "まとめて見る", en: "Clustering" },
    summary: {
      ja: "複数の手がかりがそろうアドレスを、同じ操作者と考える。取引所や交換プールで間違えやすい。",
      en: "Treat addresses that share several clues as one operator. Exchanges and swap pools are easy to misread.",
    },
  },
  {
    id: "delegation",
    requires: ["allowance"],
    title: { ja: "ウォレットの委任", en: "Wallet delegation" },
    summary: {
      ja: "EIP-7702 のように、ウォレットの動きそのものを別のコードに任せる仕組み。",
      en: "Mechanisms such as EIP-7702 hand a wallet’s behavior itself to other code.",
    },
  },
  {
    id: "swap",
    requires: ["allowance", "fan-out"],
    title: { ja: "交換プールの先", en: "Beyond a swap pool" },
    summary: {
      ja: "別のトークンに替わったあとを、交換のイベントから追う。",
      en: "Use swap events to keep following funds after they become another token.",
    },
  },
  {
    id: "signing",
    requires: ["infrastructure", "allowance"],
    title: { ja: "署名の照合", en: "Checking before signing" },
    summary: {
      ja: "署名する側が、出金の記録・宛先・上限額を自分で確かめる。",
      en: "The signer itself checks the withdrawal record, the destination and the limit.",
    },
  },
  {
    id: "bridge",
    requires: ["clustering"],
    title: { ja: "ブリッジの前後", en: "Across a bridge" },
    summary: {
      ja: "チェーンを移る前と後の記録を、番号と手数料で結びつける。",
      en: "Join the records on both chains using the transfer number and the fee.",
    },
  },
  {
    id: "mixing",
    requires: ["clustering"],
    title: { ja: "混ぜる仕組みと限界", en: "Mixing and its limits" },
    summary: {
      ja: "CoinJoin のように複数人の送金を混ぜると、入力をまとめる考え方が使えなくなる。",
      en: "When several people’s payments are combined, as in CoinJoin, grouping by inputs stops working.",
    },
  },
  {
    id: "key-splitting",
    requires: ["signing"],
    title: { ja: "鍵を分けて持つ", en: "Splitting keys" },
    summary: {
      ja: "MPC やマルチシグで鍵を分ける。分けても、署名の中身を確かめる仕事はなくならない。",
      en: "MPC and multisig split a key. Someone still has to check what is being signed.",
    },
  },
  {
    id: "deposit",
    requires: ["bridge"],
    title: { ja: "取引所の入金アドレス", en: "Exchange deposit addresses" },
    summary: {
      ja: "取引所が利用者ごとに割り当てる受取口。持ち主は取引所への照会で確かめる。",
      en: "An inbox an exchange assigns to each customer. Only the exchange can say who the customer is.",
    },
  },
  {
    id: "freezing",
    requires: ["deposit"],
    title: { ja: "凍結と連絡", en: "Freezing and reporting" },
    summary: {
      ja: "発行体や取引所が止められるうちに、証拠をそろえて頼む。",
      en: "Ask issuers and exchanges with evidence while the funds can still be stopped.",
    },
  },
];
