import { SOURCES } from "./sources.js?v=aac25d202e";

// 第1話「最初の3時間」。ここに出る取引所・アドレス・取引・コントラクト・ドメインは
// すべて架空です。アドレスには、実在の形式では使えない「FAKE」とハイフンを入れています。
const t = (ja, en) => ({ ja, en });
const mono = (text) => ({ ja: text, en: text });

// ---- 1. 資金の流れ（Bitcoin 型） ----

const btcNode = (id, at, format, uses, state) => ({
  id,
  at,
  kind: "address",
  address: `${format}-FAKE-${id.toLowerCase()}`,
  facts: [
    { label: t("形式", "Format"), value: mono(`${format}…`) },
    {
      label: t("それまでの利用", "Earlier use"),
      value: uses === 0 ? t("なし（初めて）", "None (first use)") : t(`${uses}回`, `${uses} times`),
    },
    {
      label: t("いまの状態", "Status now"),
      value: state === "spent" ? t("使用済み", "Spent") : t("まだ使われていない", "Not spent yet"),
    },
  ],
});
const btcEdge = (tx, time, from, to, amount) => ({ tx, time, from, to, amount, asset: "BTC" });

const btcGraph = {
  id: "btc-graph",
  kind: "graph",
  title: t("送金グラフ", "Transfer graph"),
  lead: t(
    "丸はアドレス、線は送金です。＋の付いたアドレスを選ぶと、その先の送金が開きます。",
    "Circles are addresses and lines are transfers. Select an address marked + to open what it sent next.",
  ),
  unit: "BTC",
  digits: 4,
  start: ["HOT", "K0"],
  nodes: [
    {
      id: "HOT",
      at: [0, 2],
      kind: "service",
      address: "bc1q-FAKE-nagisa-hot",
      facts: [
        {
          label: t("持ち主", "Owner"),
          value: t("ナギサ取引所の出金用ウォレット", "Nagisa Exchange, withdrawal wallet"),
        },
      ],
    },
    btcNode("K0", [1, 2], "bc1q", 0, "spent"),
    btcNode("K1", [2, 1], "3", 31, "unspent"),
    btcNode("K2", [2, 3], "bc1q", 0, "spent"),
    btcNode("K3", [3, 1], "bc1q", 0, "spent"),
    btcNode("K4", [3, 3], "bc1q", 0, "spent"),
    btcNode("K5", [3, 4], "bc1q", 0, "unspent"),
    btcNode("K6", [4, 0], "bc1q", 0, "unspent"),
    btcNode("K7", [4, 1], "bc1q", 0, "spent"),
    btcNode("K8", [4, 2.5], "bc1q", 0, "spent"),
    btcNode("K9", [4, 4], "3", 214, "unspent"),
    btcNode("K10", [5, 0], "bc1q", 0, "unspent"),
    btcNode("K11", [5, 1], "bc1q", 0, "unspent"),
    btcNode("K12", [5, 2], "bc1p", 0, "unspent"),
    btcNode("K13", [5, 3], "bc1q", 0, "spent"),
    btcNode("K14", [5, 4], "bc1p", 0, "spent"),
    btcNode("K15", [6, 1], "bc1q", 0, "unspent"),
    btcNode("K16", [6, 2], "bc1q", 0, "unspent"),
    btcNode("K17", [6, 3], "bc1q", 3, "unspent"),
    btcNode("K18", [6, 4], "bc1p", 0, "unspent"),
    btcNode("K19", [6, 5], "bc1p", 0, "unspent"),
  ],
  edges: [
    btcEdge("TX-0", "T+00:00", "HOT", "K0", 120),
    btcEdge("TX-1", "T+00:04", "K0", "K1", 2),
    btcEdge("TX-1", "T+00:04", "K0", "K2", 117.9999),
    btcEdge("TX-2", "T+00:09", "K2", "K3", 1.5),
    btcEdge("TX-2", "T+00:09", "K2", "K4", 114.9998),
    btcEdge("TX-2", "T+00:09", "K2", "K5", 1.5),
    btcEdge("TX-3", "T+00:15", "K4", "K8", 24.9997),
    btcEdge("TX-3", "T+00:15", "K4", "K9", 90),
    btcEdge("TX-4", "T+00:22", "K8", "K12", 7.2007),
    btcEdge("TX-4", "T+00:22", "K8", "K13", 9.4862),
    btcEdge("TX-4", "T+00:22", "K8", "K14", 8.3127),
    btcEdge("TX-5", "T+00:30", "K13", "K15", 3),
    btcEdge("TX-5", "T+00:30", "K13", "K16", 5.2361),
    btcEdge("TX-5", "T+00:30", "K13", "K17", 1.25),
    btcEdge("TX-6", "T+00:31", "K3", "K6", 0.7),
    btcEdge("TX-6", "T+00:31", "K3", "K7", 0.7999),
    btcEdge("TX-7", "T+00:36", "K7", "K10", 0.3),
    btcEdge("TX-7", "T+00:36", "K7", "K11", 0.4998),
    btcEdge("TX-8", "T+00:37", "K14", "K18", 4),
    btcEdge("TX-8", "T+00:37", "K14", "K19", 4.3126),
  ],
};

const peelCheckpoint = {
  id: "peel",
  viewpoint: "flow",
  time: "T+00:40",
  teaches: ["transaction", "change", "peeling"],
  title: t("お釣りを見分けて、本線を追う", "Tell the change apart and follow the main line"),
  story: [
    t(
      "事故の始まりに、ナギサの出金用ウォレットから 120 BTC が K0 へ送られました。K0 に入った資金は、30分のあいだに何度も分けられています。",
      "At the start of the incident, 120 BTC left Nagisa’s withdrawal wallet for K0. Over the next 30 minutes the money was split again and again.",
    ),
    t(
      "Bitcoin 型のチェーンでは、持っている分を一度に全部使い、余りを自分の別のアドレスへ戻します。この余りが「お釣り」です。お釣りを追えば、まだ動いていない残りに着きます。",
      "On a Bitcoin-type chain you spend everything you hold at once and send the remainder back to another address of your own. That remainder is the change. Follow it and you reach what has not moved yet.",
    ),
  ],
  views: [
    btcGraph,
    {
      id: "btc-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("アドレス", "Address"),
          text: t(
            "資金の受取口です。口座番号に似ていますが、持ち主の名前は書かれていません。",
            "A place that receives funds. It works like an account number, but no owner’s name is written on it.",
          ),
        },
        {
          term: t("トランザクション（TX）", "Transaction (TX)"),
          text: t(
            "1回の送金の記録です。どこから出て、どこへいくら入ったかを誰でも読めます。",
            "The record of one transfer. Anyone can read where it came from and how much went where.",
          ),
        },
        {
          term: t("出力", "Output"),
          text: t(
            "1回の送金で作られる受取分です。支払いとお釣りが並びますが、どちらがお釣りかは書かれていません。",
            "A share created by a transfer. Payments and change sit side by side, and nothing says which one is the change.",
          ),
        },
        {
          term: t("お釣りの例", "An example of change"),
          text: t(
            "10 を持つアドレスが、2 と 7.9999 に分けたとします。2 は切りのよい支払い、7.9999 は残りから手数料 0.0001 を引いた額と読めます。",
            "Suppose an address holding 10 splits it into 2 and 7.9999. You can read 2 as a round payment and 7.9999 as the rest after a 0.0001 fee.",
          ),
        },
        {
          term: t("アドレスの形式", "Address format"),
          text: t(
            "先頭の文字（bc1q、bc1p、3）は、ウォレットの方式を表します。多くのウォレットは、お釣りを自分と同じ形式のアドレスへ戻します。",
            "The first characters (bc1q, bc1p, 3) show the wallet’s scheme. Most wallets return change to an address of the same format as their own.",
          ),
        },
        {
          term: t("peeling chain", "Peeling chain"),
          text: t(
            "まとまった額から少しずつはがして送り、残りを新しいアドレスへ移すことを繰り返す動きです。",
            "A pattern that keeps peeling small pieces off a large sum while the rest moves to a new address.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "K0 から始めて、お釣りを受けたアドレスを順に選んでください。最後は、まだ使われていない残りのアドレスです。ホップ（1回の移動）ごとに、お釣りだと決めた手がかりも選びます。",
      "Starting at K0, pick the addresses that received the change, in order, until you reach the remainder that has not been spent. For every hop (one move), also pick the clue that settled it.",
    ),
    parts: [
      {
        id: "trail",
        type: "trail",
        view: "btc-graph",
        start: "K0",
        clues: [
          {
            id: "round",
            label: t("ほかは、どれも切りのよい額だった", "All others were round amounts"),
          },
          {
            id: "format",
            label: t("入力と同じ形式は、これだけだった", "Only this has the input’s format"),
          },
          {
            id: "reused",
            label: t("ほかは、どれも使用歴があった", "All others had been used before"),
          },
          { id: "largest", label: t("いちばん大きい額だった", "It was the largest amount") },
        ],
        answer: [
          { node: "K2", clues: ["round", "format", "reused"] },
          { node: "K4", clues: ["round"] },
          { node: "K8", clues: ["round", "format", "reused"] },
          { node: "K13", clues: ["format"] },
          { node: "K16", clues: ["round"] },
        ],
      },
    ],
    hints: [
      t(
        "ホップごとに、出力の額・形式・それまでの利用を並べて見ます。どれか1つだけが仲間外れになっていないかを探します。",
        "At each hop, line up the amount, format and earlier use of the outputs. Look for the one that does not fit with the others.",
      ),
      t(
        "例：5 が 3 と 1.9999 に分かれ、3 は前に50回使われたアドレスだった。切りのよい額で、よく使われるアドレスは支払い先らしい。残る 1.9999 がお釣りです。額の大小は使っていません。",
        "Example: 5 is split into 3 and 1.9999, and the address that got 3 had been used 50 times. A round amount to a well-used address looks like a payment, so 1.9999 is the change. Size played no part.",
      ),
      t(
        "「ほかは、どれも」の手がかりは、残りの出力すべてにあてはまるときだけ使えます。TX-4 は3つとも端数なので、額では決まりません。K8 と同じ形式で受けた出力がいくつあるかを数えてください。",
        "A clue only counts when it holds for every other output. In TX-4 all three amounts are uneven, so amounts settle nothing. Count how many outputs share K8’s format.",
      ),
    ],
    mistakes: [
      {
        when: "clue:largest",
        say: t(
          "「いちばん大きい額」は、どのホップでも使える手がかりでしょうか。大きな支払いをすれば、お釣りのほうが小さくなります。",
          "Does “the largest amount” work at every hop? After a big payment, the change is the smaller part.",
        ),
      },
      {
        when: "K9",
        say: t(
          "大きな額が入ったアドレスの、それまでの利用回数を見てください。",
          "Check how often the address that received the large amount had been used before.",
        ),
      },
      {
        when: "K14",
        say: t(
          "TX-4 の3つの出力を、アドレスの先頭の文字で比べてみてください。",
          "Compare the three outputs of TX-4 by the first characters of their addresses.",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "本線をそう判断した理由を確かめます。グラフの記録から言えることだけを、すべて選んでください。",
      "Now check your reasoning. Select every statement that the records in the graph support, and nothing else.",
    ),
    parts: [
      {
        id: "claims",
        type: "select",
        options: [
          {
            id: "a",
            label: t(
              "本線のアドレスは、どれも入力と同じ bc1q の形式だった",
              "Every address on the main line had the same bc1q format as its input",
            ),
          },
          {
            id: "b",
            label: t(
              "本線の出力は、どのホップでもいちばん大きい額だった",
              "The main-line output was the largest amount at every hop",
            ),
          },
          {
            id: "c",
            label: t(
              "本線のアドレスは、どれもそのとき初めて使われた",
              "Every address on the main line was being used for the first time",
            ),
          },
          {
            id: "d",
            label: t(
              "端数のある額の出力は、必ずお釣りだった",
              "Every output with an uneven amount was change",
            ),
          },
          {
            id: "e",
            label: t(
              "TX-4 では、額だけを見てもお釣りを決められなかった",
              "In TX-4, amounts alone could not identify the change",
            ),
          },
          {
            id: "f",
            label: t(
              "K16 の持ち主の名前まで分かった",
              "We learned the name of the person who owns K16",
            ),
          },
          {
            id: "g",
            label: t(
              "K9 に入った 90 BTC は支払いらしいので、本線とは別に追う必要がある",
              "The 90 BTC sent to K9 looks like a payment, so it needs its own separate trace",
            ),
          },
          {
            id: "h",
            label: t(
              "本線をたどれば、盗まれた 120 BTC の行き先はすべて分かる",
              "Following the main line accounts for all 120 stolen BTC",
            ),
          },
        ],
        answer: ["a", "c", "e", "g"],
      },
    ],
    hints: [
      t(
        "「どれも」「必ず」「すべて」と書かれた文は、合わない例が1つでもあれば選べません。",
        "A statement that says “every” or “all” fails as soon as you find one example that does not fit.",
      ),
      t(
        "K2・K4・K8・K13・K16 を1つずつ開き、形式・それまでの利用・額を書き出して、文と見比べます。",
        "Open K2, K4, K8, K13 and K16 one by one, note the format, earlier use and amount, and compare them with each statement.",
      ),
    ],
    mistakes: [
      {
        when: "b",
        say: t(
          "TX-3 の2つの出力の額を、もう一度比べてください。",
          "Compare the two amounts in TX-3 once more.",
        ),
      },
      {
        when: "f",
        say: t(
          "アドレスの画面に、名前は書かれていましたか。",
          "Did any address page show a person’s name?",
        ),
      },
    ],
  },
  explanation: {
    body: [
      t(
        "手がかりは、額・形式・使われ方の3つでした。1つだけに頼ると外れます。TX-3 では 90 BTC という大きいほうが支払いで、小さい 24.9997 BTC がお釣りでした。TX-4 では額に差がなく、決め手はアドレスの形式だけでした。",
        "There were three clues: amount, format and earlier use. Relying on just one goes wrong. In TX-3 the larger 90 BTC was the payment and the smaller 24.9997 BTC was the change. In TX-4 the amounts said nothing and only the format settled it.",
      ),
      t(
        "これは推定です。送る側が形式や額をそろえれば、手がかりは消えます。報告書には「お釣りと考えられる」と書き、断定はしません。",
        "This is an inference. If the sender makes the formats and amounts alike, the clues disappear. A report should say “likely change” and stop short of stating it as fact.",
      ),
      t(
        "K16 の 5.2361 BTC は、まだ動いていません。次に動いたらすぐ分かるように、監視リストへ入れます。",
        "The 5.2361 BTC at K16 has not moved. Put it on the watch list so that you learn the moment it does.",
      ),
    ],
    real: t(
      "TRM Labs によると、実際の事件では 18,270 BTC が攻撃者のアドレスへ送られ、同じブロックの中で 1,000 BTC や 100 BTC の切りのよい額に分けられ始めました。お釣りの推定に限界があることは、研究でも確かめられています。",
      "TRM Labs reports that in the real case 18,270 BTC went to an attacker address and began to be split into round pieces of 1,000 and 100 BTC inside the same block. Research has also examined how far guesses about change can be trusted.",
    ),
    sources: [SOURCES.trmTheft, SOURCES.clustering],
  },
};

// ---- 2. コントラクトとイベントログ ----

const TOKEN_CODE = `contract KUSD {
  address issuer;  // 発行体 / the issuer
  mapping(address => uint256) balanceOf;
  mapping(address => mapping(address => uint256)) allowance;
  mapping(address => bool) isFrozen;

  event Transfer(address from, address to, uint256 value);
  event Approval(address owner, address spender, uint256 value);

  function transfer(address to, uint256 value) external {
    _move(msg.sender, to, value);
  }

  function approve(address spender, uint256 value) external {
    allowance[msg.sender][spender] = value;
    emit Approval(msg.sender, spender, value);
  }

  function transferFrom(address from, address to, uint256 value) external {
    require(allowance[from][msg.sender] >= value);
    allowance[from][msg.sender] -= value;
    _move(from, to, value);
  }

  function freeze(address account) external {
    require(msg.sender == issuer);
    isFrozen[account] = true;
  }

  function _move(address from, address to, uint256 value) internal {
    require(!isFrozen[from]);
    balanceOf[from] -= value;
    balanceOf[to] += value;
    emit Transfer(from, to, value);
  }
}`;

const callRow = (id, time, caller, call, event) => ({
  id,
  cells: [mono(id), mono(time), mono(caller), mono(call), event],
});
const transferEvent = (from, to, value) => mono(`Transfer ${from} → ${to} ${value}`);

const allowanceCheckpoint = {
  id: "allowance",
  viewpoint: "contract",
  time: "T+00:45",
  teaches: ["token", "allowance"],
  title: t("出金を止めたのに、なぜ流れ続けたのか", "Why did funds keep leaving after the pause?"),
  story: [
    t(
      "ナギサは T+00:20 に出金を止めました。ところが Tron 型のチェーンでは、そのあとも KUSD がホットウォレットから出ています。",
      "Nagisa paused withdrawals at T+00:20. On the Tron-type chain, however, KUSD kept leaving the hot wallet afterwards.",
    ),
    t(
      "KUSD は架空のステーブルコインです。残高や送金は、コントラクトというチェーン上のプログラムが管理します。コードと記録を読み合わせて、理由を突き止めてください。",
      "KUSD is a fictional stablecoin. Its balances and transfers are handled by a contract, a program that lives on the chain. Read the code against the records and find the reason.",
    ),
  ],
  views: [
    {
      id: "calls",
      kind: "table",
      title: t("呼び出しの記録", "Call log"),
      lead: t(
        "KUSD のコントラクトが呼ばれた順です。呼び出し元は、コードの中の msg.sender にあたります。",
        "Calls to the KUSD contract, in order. The caller is msg.sender in the code.",
      ),
      columns: [
        t("番号", "No."),
        t("時刻", "Time"),
        t("呼び出し元", "Caller"),
        t("呼び出し", "Call"),
        t("イベント", "Event"),
      ],
      rows: [
        callRow(
          "K-001",
          "T−00:40",
          "HOT",
          "transfer(U1, 1,200)",
          transferEvent("HOT", "U1", "1,200"),
        ),
        callRow(
          "K-002",
          "T+00:01",
          "HOT",
          "approve(X1, 9,000,000)",
          mono("Approval HOT → X1 9,000,000"),
        ),
        callRow(
          "K-003",
          "T+00:05",
          "X1",
          "transferFrom(HOT, D0, 2,500,000)",
          transferEvent("HOT", "D0", "2,500,000"),
        ),
        callRow(
          "K-004",
          "T+00:08",
          "HOT",
          "approve(PAY, 50,000)",
          mono("Approval HOT → PAY 50,000"),
        ),
        callRow("K-005", "T+00:12", "HOT", "transfer(W9, 800)", transferEvent("HOT", "W9", "800")),
        {
          id: "pause",
          note: t(
            "T+00:20 ナギサが出金画面と出金処理を停止",
            "T+00:20 Nagisa stops the withdrawal page and withdrawal processing",
          ),
        },
        callRow(
          "K-006",
          "T+00:26",
          "X1",
          "transferFrom(HOT, D0, 3,500,000)",
          transferEvent("HOT", "D0", "3,500,000"),
        ),
        callRow(
          "K-007",
          "T+00:33",
          "PAY",
          "transferFrom(HOT, V1, 20,000)",
          transferEvent("HOT", "V1", "20,000"),
        ),
        callRow(
          "K-008",
          "T+00:39",
          "X1",
          "transferFrom(HOT, D0, 3,500,000)",
          t("なし（失敗して取り消し）", "None (failed and reverted)"),
        ),
      ],
    },
    {
      id: "token-code",
      kind: "code",
      title: t("KUSD のコード", "KUSD code"),
      lead: t(
        "練習用に短くしたコードです。msg.sender は「この関数を呼んだアドレス」を指します。",
        "A shortened contract for this exercise. msg.sender means “the address that called this function”.",
      ),
      code: TOKEN_CODE,
    },
    {
      id: "contacts",
      kind: "table",
      title: t("アドレス帳", "Address book"),
      columns: [t("名前", "Name"), t("アドレス", "Address"), t("分かっていること", "What we know")],
      rows: [
        [
          "HOT",
          "T-FAKE-nagisa-hot",
          t("ナギサ取引所のホットウォレット", "Nagisa Exchange hot wallet"),
        ],
        [
          "X1",
          "T-FAKE-x1",
          t(
            "見覚えのないコントラクト。コードは非公開。事故の1時間前に作られた",
            "Unknown contract, code not published, created one hour before the incident",
          ),
        ],
        [
          "PAY",
          "T-FAKE-nagisa-pay",
          t(
            "ナギサの手数料支払い用。社内台帳に登録があり、毎日同じ時刻に許可を受ける",
            "Nagisa’s fee payer. Listed in the internal register and approved at the same time every day",
          ),
        ],
        [
          "D0",
          "T-FAKE-d0",
          t(
            "事故の30分前に初めて現れた受取先",
            "Recipient first seen 30 minutes before the incident",
          ),
        ],
        [
          "U1 / W9 / V1",
          "T-FAKE-u1 / w9 / v1",
          t("利用者2人と、登録済みの取引先", "Two customers and a registered supplier"),
        ],
      ].map(([name, address, known]) => ({ id: name, cells: [mono(name), mono(address), known] })),
    },
    {
      id: "contract-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("ホットウォレット", "Hot wallet"),
          text: t(
            "すぐ出金できるように、ネットワークにつないだまま使うウォレットです。",
            "A wallet kept connected to the network so that withdrawals can be paid right away.",
          ),
        },
        {
          term: t("ステーブルコイン", "Stablecoin"),
          text: t(
            "1枚が1ドルなどの決まった価値になるように、発行体が管理するトークンです。Tron で広く使われる規格が TRC-20 です。",
            "A token whose issuer keeps one unit worth a fixed value, such as one dollar. TRC-20 is the common token standard on Tron.",
          ),
        },
        {
          term: t("イベント", "Event"),
          text: t(
            "コントラクトが動いたことを知らせる記録です。emit と書かれた行で残ります。",
            "A record that a contract did something. It is written by lines that say emit.",
          ),
        },
        {
          term: t("require", "require"),
          text: t(
            "かっこの中の条件が成り立たないとき、その呼び出しをまるごと取り消す命令です。",
            "A check that cancels the whole call when the condition in brackets is not met.",
          ),
        },
        {
          term: t("allowance（許可の残り）", "allowance (what is left of a permission)"),
          text: t(
            "「この相手が、あといくらまで持っていってよいか」の表です。例：100 を許可し、30 を使えば、残りは 70 です。",
            "A table of how much each party may still take. Example: approve 100, let 30 be used, and 70 is left.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "出金を止めたあとも KUSD が出ていった仕組みを、記録とコードから特定してください。",
      "Use the records and the code to pin down how KUSD kept leaving after the pause.",
    ),
    parts: [
      {
        id: "mechanism",
        type: "fields",
        fields: [
          {
            id: "grant",
            kind: "text",
            label: t(
              "見覚えのない相手に許可を渡した記録の番号",
              "Number of the call that gave permission to the unknown party",
            ),
            example: t("例：K-001", "e.g. K-001"),
            accept: ["K-002", "K002", "K-2"],
            candidates: ["K-001", "K-002", "K-003", "K-004", "K-005", "K-006", "K-007", "K-008"],
          },
          {
            id: "function",
            kind: "text",
            label: t(
              "停止後に、許可を使って KUSD を動かした関数の名前",
              "Name of the function that used the permission to move KUSD after the pause",
            ),
            example: t("例：freeze", "e.g. freeze"),
            accept: ["transferFrom"],
            candidates: ["transfer", "approve", "transferFrom", "freeze", "_move"],
          },
          {
            id: "left",
            kind: "number",
            label: t(
              "T+00:45 の時点で、X1 があと動かせる上限",
              "How much X1 can still move at T+00:45",
            ),
            unit: "KUSD",
            example: t("例：1,200", "e.g. 1,200"),
            answer: 3000000,
          },
        ],
      },
    ],
    hints: [
      t(
        "停止後の行を見て、「誰が」「どの関数を」呼んだかを書き出します。HOT が自分で送った行と、ほかの相手が HOT から持っていった行を分けてください。",
        "For the rows after the pause, write down who called which function. Separate the rows where HOT sent funds itself from those where someone else took funds from HOT.",
      ),
      t(
        "例：A が B に 100 を approve し、B が transferFrom で 30 を動かした。コードの「allowance -= value」で、残りは 100 − 30 = 70 です。require に引っかかって失敗した呼び出しは、残りを減らしません。",
        "Example: A approves 100 for B, and B moves 30 with transferFrom. The line “allowance -= value” leaves 100 − 30 = 70. A call that fails at require does not reduce what is left.",
      ),
      t(
        "X1 への許可は1回だけです。そこから、X1 が呼んで成功した行の額をすべて引いてください。K-008 が成功したかどうかは、イベントの欄で分かります。",
        "X1 was approved only once. From that amount, subtract every successful call made by X1. The event column tells you whether K-008 succeeded.",
      ),
    ],
    mistakes: [
      {
        when: "left=9000000",
        say: t(
          "許可した額のうち、すでに使われた分がコードの中でどうなるかを読んでください。",
          "Read what the code does with the part of the permission that has already been used.",
        ),
      },
      {
        when: "left=0",
        say: t(
          "K-008 が失敗した理由を、コードの require と見比べてください。残りがなくなったとは限りません。",
          "Compare the failure of K-008 with the require line. It does not have to mean that nothing is left.",
        ),
      },
      {
        when: "grant=k-004",
        say: t(
          "許可を受けた相手を、アドレス帳で確かめてください。",
          "Look up the party that received the permission in the address book.",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "止め方を間違えないために、コードと記録から言えることだけを、すべて選んでください。",
      "To choose the right way to stop it, select every statement the code and records support, and nothing else.",
    ),
    parts: [
      {
        id: "claims",
        type: "select",
        options: [
          {
            id: "a",
            label: t(
              "K-008 が失敗したのは、出金の停止が効いたからだ",
              "K-008 failed because the withdrawal pause took effect",
            ),
          },
          {
            id: "b",
            label: t(
              "出金の停止は、コントラクトの中の allowance を変えていない",
              "Pausing withdrawals did not change the allowance inside the contract",
            ),
          },
          {
            id: "c",
            label: t(
              "ホットウォレットから approve(X1, 0) を呼べば、残りの許可を消せる",
              "Calling approve(X1, 0) from the hot wallet removes what is left of the permission",
            ),
          },
          {
            id: "d",
            label: t(
              "発行体が X1 を凍結すれば、ホットウォレットからの流出も止まる",
              "If the issuer freezes X1, the outflow from the hot wallet stops too",
            ),
          },
          {
            id: "e",
            label: t(
              "K-006 を実行するのに、ホットウォレットの新しい署名は要らなかった",
              "K-006 did not need a new signature from the hot wallet",
            ),
          },
          {
            id: "f",
            label: t(
              "K-004 の許可も、攻撃者に渡したものだ",
              "The permission in K-004 was also given to the attacker",
            ),
          },
          {
            id: "g",
            label: t(
              "発行体が D0 を凍結すれば、D0 に入った KUSD は動かせなくなる",
              "If the issuer freezes D0, the KUSD held at D0 can no longer move",
            ),
          },
          {
            id: "h",
            label: t(
              "許可は、時間がたてば自動で消える",
              "The permission expires on its own after a while",
            ),
          },
        ],
        answer: ["b", "c", "e", "g"],
      },
    ],
    hints: [
      t(
        "凍結について考えるときは、_move の1行目を読みます。調べているのは from・to・msg.sender のうち、どれでしょうか。",
        "For statements about freezing, read the first line of _move. Which one does it check: from, to or msg.sender?",
      ),
      t(
        "X1 が transferFrom(HOT, D0, …) を呼ぶとき、from は HOT、msg.sender は X1 です。文ごとに、この2つを当てはめて動きを追ってください。",
        "When X1 calls transferFrom(HOT, D0, …), from is HOT and msg.sender is X1. Put those two into the code and follow it for each statement.",
      ),
    ],
    mistakes: [
      {
        when: "d",
        say: t(
          "凍結の確認に使われているのは、呼び出し元でしょうか、それとも資金が出ていくアドレスでしょうか。",
          "Does the freeze check look at the caller, or at the address the funds leave from?",
        ),
      },
      {
        when: "a",
        say: t(
          "K-007 は停止のあとでも成功しています。K-008 との違いは何でしょうか。",
          "K-007 also came after the pause and succeeded. What is different about K-008?",
        ),
      },
    ],
  },
  explanation: {
    body: [
      t(
        "approve は「この相手が、この額まで持っていってよい」という許可を、コントラクトの中に残します。取引所の出金システムの外にあるので、出金画面を止めても消えません。",
        "approve leaves a permission inside the contract: this party may take up to this amount. It lives outside the exchange’s withdrawal system, so pausing withdrawals does not remove it.",
      ),
      t(
        "残りは 9,000,000 − 2,500,000 − 3,500,000 = 3,000,000 KUSD です。K-008 は、残りより多い額を求めたので失敗しました。額を下げれば、まだ通ります。",
        "What is left is 9,000,000 − 2,500,000 − 3,500,000 = 3,000,000 KUSD. K-008 failed because it asked for more than that. A smaller request would still go through.",
      ),
      t(
        "止める手は2つあります。ホットウォレットから approve(X1, 0) を呼ぶこと。発行体に頼むなら、呼び出し役の X1 ではなく、資金が出ていく側のアドレスを凍結することです。このコードが調べるのは from だけだからです。",
        "There are two ways to stop it. Call approve(X1, 0) from the hot wallet. Or, if you ask the issuer, freeze the address the funds leave from instead of X1, the caller, because this code only checks from.",
      ),
    ],
    real: t(
      "実際の事件で使われたのは、TRC-20 の approve ではなく、Ethereum の EIP-7702 という委任の仕組みでした。Binance は、出金を止めてもチェーン上の許可は自動では無効にならず、取り消しに別の取引が必要だったと説明しています。仕組みは違いますが、「許可がチェーンの上に残る」という点は同じです。",
      "The real case used EIP-7702, a delegation mechanism on Ethereum, not TRC-20 approve. Binance explained that suspending withdrawals did not invalidate the on-chain authorizations and that further transactions were needed to revoke them. The mechanism differs, but the point is the same: the permission stays on the chain.",
    ),
    sources: [SOURCES.darkReading, SOURCES.bleepingInterview, SOURCES.eip7702],
  },
};

// ---- 3. 自動の分割とクラスタリング ----

const TRON_CANDIDATES = [
  // id, 位置, 最初の利用, 取引数, 取引相手の数, KUSD の残高
  ["W1", [2, 2.5], "T+00:28", 3, 3, "0"],
  ["W2", [2, 0.5], "T+00:28", 4, 4, "0"],
  ["W3", [2, 3.5], t("190日前", "190 days ago"), "48,210", "9,300+", "31,404,118"],
  ["W4", [3, 0], "T+00:28", 2, 2, "680,000"],
  ["W5", [2, 4.5], "T+00:55", 3, 3, "0"],
  ["W6", [3, 3], "T+00:28", 1, 1, "0"],
  ["W7", [3, 1], t("73日前", "73 days ago"), 58, 21, "0"],
  ["W8", [3, 2], "T+00:28", 3, 3, "0"],
  ["W9", [3, 5], t("402日前", "402 days ago"), 126, 17, "0"],
  ["W10", [3, 4], t("41日前", "41 days ago"), 9, 4, "0"],
];
const text = (value) => (typeof value === "object" ? value : mono(String(value)));

const tronNode = (id, at, first, count, peers, balance) => ({
  id,
  at,
  kind: "address",
  address: `T-FAKE-${id.toLowerCase()}`,
  facts: [
    { label: t("最初の利用", "First used"), value: text(first) },
    { label: t("取引の数", "Transactions"), value: text(count) },
    { label: t("取引相手の数", "Counterparties"), value: text(peers) },
    { label: t("KUSD の残高", "KUSD balance"), value: text(balance) },
  ],
});
const tronEdge = (time, from, to, amount, asset = "KUSD") => ({
  tx: `${from}-${to}`,
  time,
  from,
  to,
  amount,
  asset,
});

const tronGraph = {
  id: "tron-graph",
  kind: "graph",
  title: t("送金グラフ", "Transfer graph"),
  lead: t(
    "実線は KUSD、点線は TRX の送金です。アドレスを選ぶと、入金と送金の時刻が出ます。",
    "Solid lines are KUSD and dashed lines are TRX. Select an address to see when it received and sent funds.",
  ),
  unit: "KUSD",
  digits: 0,
  open: true,
  nodes: [
    {
      ...tronNode("F0", [0, 0], "T+00:21", 6, 6, "0"),
      facts: [
        { label: t("最初の利用", "First used"), value: mono("T+00:21") },
        {
          label: t("していること", "Activity"),
          value: t("1 TRX を5つのアドレスへ送った", "Sent 1 TRX to each of five addresses"),
        },
      ],
    },
    {
      id: "HOT",
      at: [0, 5],
      kind: "service",
      address: "T-FAKE-nagisa-hot",
      facts: [
        {
          label: t("持ち主", "Owner"),
          value: t("ナギサ取引所のホットウォレット", "Nagisa Exchange hot wallet"),
        },
      ],
    },
    tronNode("D0", [1, 2], "T−00:30", 9, 8, "0"),
    ...TRON_CANDIDATES.map((candidate) => tronNode(...candidate)),
    tronNode("C0", [4, 2.5], "T+00:40", 6, 6, "4,425,000"),
    {
      id: "M0",
      at: [4, 3.5],
      kind: "service",
      address: "T-FAKE-minato-hot",
      facts: [
        {
          label: t("持ち主", "Owner"),
          value: t("ミナト取引所のホットウォレット", "Minato Exchange hot wallet"),
        },
      ],
    },
  ],
  edges: [
    tronEdge("T+00:28:10", "F0", "W1", 1, "TRX"),
    tronEdge("T+00:28:12", "F0", "W2", 1, "TRX"),
    tronEdge("T+00:28:15", "F0", "W4", 1, "TRX"),
    tronEdge("T+00:28:17", "F0", "W6", 1, "TRX"),
    tronEdge("T+00:28:20", "F0", "W8", 1, "TRX"),
    tronEdge("T+00:55:10", "W2", "W5", 1, "TRX"),
    tronEdge("T+00:05:00", "HOT", "D0", 2500000),
    tronEdge("T+00:26:00", "HOT", "D0", 3500000),
    tronEdge("T+00:12:00", "HOT", "W9", 800),
    tronEdge("T+00:50:00", "D0", "W1", 760000),
    tronEdge("T+00:51:31", "D0", "W2", 1040000),
    tronEdge("T+00:53:00", "D0", "W3", 900000),
    tronEdge("T+00:54:32", "D0", "W4", 680000),
    tronEdge("T+00:56:01", "D0", "W5", 1120000),
    tronEdge("T+00:57:30", "D0", "W8", 830000),
    tronEdge("T+00:59:02", "D0", "W10", 670000),
    tronEdge("T+00:47:05", "W7", "C0", 5000),
    tronEdge("T+00:52:20", "W1", "C0", 760000),
    tronEdge("T+00:53:40", "W2", "C0", 1040000),
    tronEdge("T+00:58:10", "W5", "C0", 1120000),
    tronEdge("T+00:59:45", "W8", "C0", 830000),
    tronEdge("T+01:01:12", "W10", "C0", 670000),
    tronEdge("T+00:31:00", "W9", "M0", 800),
  ],
};

const clusterCheckpoint = {
  id: "cluster",
  viewpoint: "flow",
  time: "T+01:10",
  teaches: ["fan-out", "clustering"],
  title: t("同じ操作者のアドレスをまとめる", "Group the addresses run by one operator"),
  story: [
    t(
      "D0 に集まった 6,000,000 KUSD は、T+00:50 から細かく分けられました。まわりには、関係のない利用者やサービスのアドレスも写り込んでいます。",
      "From T+00:50 the 6,000,000 KUSD collected at D0 was broken into smaller sums. Addresses of unrelated customers and services show up around it too.",
    ),
    t(
      "追跡デスクでは、次の3つのうち2つ以上がそろうアドレスを「同じ操作者」と扱います。① 最初の 1 TRX を、F0 か、すでに仲間と分かったアドレスから受けた。② D0 から KUSD を受けた。③ 受けた KUSD を全部 C0 へ送った。",
      "The tracing desk treats an address as “same operator” when at least two of these three hold. ① Its first 1 TRX came from F0 or from an address already in the group. ② It received KUSD from D0. ③ It sent all the KUSD it received to C0.",
    ),
  ],
  views: [
    tronGraph,
    {
      id: "profiles",
      kind: "table",
      title: t("アドレスの特徴", "Address profiles"),
      columns: [
        t("アドレス", "Address"),
        t("最初の利用", "First used"),
        t("取引の数", "Transactions"),
        t("取引相手の数", "Counterparties"),
        t("KUSD の残高（T+01:10）", "KUSD balance (T+01:10)"),
        t("公開されている名札", "Public label"),
      ],
      rows: TRON_CANDIDATES.map(([id, , first, count, peers, balance]) => ({
        id,
        cells: [
          mono(id),
          text(first),
          text(count),
          text(peers),
          text(balance),
          id === "W3" ? t("KUSD と TRX の交換プール", "KUSD/TRX swap pool") : t("なし", "None"),
        ],
      })),
    },
    {
      id: "cluster-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("最初の 1 TRX", "The first 1 TRX"),
          text: t(
            "TRX は Tron 型チェーンの基本の通貨で、手数料にも使います。新しいアドレスは、まず少しの TRX を受けて使えるようになります。",
            "TRX is the basic coin of a Tron-type chain and also pays fees. A new address becomes usable after receiving a little TRX.",
          ),
        },
        {
          term: t("クラスタリング", "Clustering"),
          text: t(
            "複数の手がかりから、同じ人やプログラムが動かしているアドレスを1つの集まりとして見ることです。",
            "Using several clues to view addresses run by the same person or program as one group.",
          ),
        },
        {
          term: t("交換プール", "Swap pool"),
          text: t(
            "トークンどうしを交換するための、共用のコントラクトです。多くの人の資金が同じアドレスを出入りします。",
            "A shared contract for exchanging one token for another. Many people’s funds pass through the same address.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "W1〜W10 から、同じ操作者と扱うアドレスをすべて選んでください。そのうえで、凍結を頼めば間に合うアドレスを1つ書いてください。",
      "From W1 to W10, select every address to treat as the same operator. Then name the one among them where a freeze request would still be in time.",
    ),
    parts: [
      {
        id: "members",
        type: "select",
        compact: true,
        label: t("同じ操作者のアドレス", "Addresses run by the same operator"),
        options: TRON_CANDIDATES.map(([id]) => ({ id, label: mono(id) })),
        answer: ["W1", "W2", "W4", "W5", "W8", "W10"],
      },
      {
        id: "holding",
        type: "fields",
        fields: [
          {
            id: "address",
            kind: "text",
            label: t(
              "選んだ中で、T+01:10 にまだ KUSD を持っているアドレス",
              "The selected address that still holds KUSD at T+01:10",
            ),
            example: t("例：W3", "e.g. W3"),
            accept: ["W4"],
            candidates: TRON_CANDIDATES.map(([id]) => id),
          },
        ],
      },
    ],
    hints: [
      t(
        "W1〜W10 の横に ①②③ の欄を作り、グラフの入金と送金を見て印を付けます。印が2つ以上のアドレスだけが対象です。",
        "Make columns ①, ② and ③ beside W1 to W10 and tick them using each address’s incoming and outgoing transfers. Only addresses with two or more ticks count.",
      ),
      t(
        "①は「すでに仲間と分かったアドレス」から受けた場合も含みます。先に印が3つそろうアドレスを決めてから、残りをもう一度見直してください。",
        "Clue ① also counts TRX that came from an address already in the group. Settle the addresses with all three ticks first, then go over the rest again.",
      ),
      t(
        "W3・W6・W7 に、印がいくつ付くか確かめてください。1つしか付かないなら外します。W10 は古いアドレスですが、②と③を見てから決めます。",
        "Count the ticks for W3, W6 and W7, and leave out any that get only one. W10 is an old address, but check ② and ③ before you decide.",
      ),
    ],
    mistakes: [
      {
        when: "W3",
        say: t(
          "取引の数と取引相手の数を見てください。1人の操作者が使うアドレスに見えますか。",
          "Look at the number of transactions and counterparties. Does this look like an address one operator would use?",
        ),
      },
      {
        when: "W7",
        say: t(
          "C0 に送ったことだけで、仲間と決めていませんか。",
          "Are you counting an address as part of the group only because it sent funds to C0?",
        ),
      },
      {
        when: "W6",
        say: t(
          "1 TRX を受けたことのほかに、手がかりはありますか。",
          "Is there any clue besides the 1 TRX it received?",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "集まりの境目をどう決めたかを確かめます。記録から言えることだけを、すべて選んでください。",
      "Check how you drew the edge of the group. Select every statement the records support, and nothing else.",
    ),
    parts: [
      {
        id: "claims",
        type: "select",
        options: [
          {
            id: "a",
            label: t(
              "C0 に KUSD を送ったアドレスは、すべて同じ操作者のものだ",
              "Every address that sent KUSD to C0 belongs to the same operator",
            ),
          },
          {
            id: "b",
            label: t(
              "W5 の最初の 1 TRX は F0 ではなく W2 から来たが、手がかり①に数えられる",
              "W5’s first 1 TRX came from W2, not F0, and still counts as clue ①",
            ),
          },
          {
            id: "c",
            label: t(
              "W3 は D0 から受け取ったが、多くの人が使う交換プールなので仲間に入れない",
              "W3 received funds from D0 but is a swap pool many people use, so it stays out of the group",
            ),
          },
          {
            id: "d",
            label: t(
              "W6 は F0 から 1 TRX を受けたので、同じ操作者だと断定できる",
              "W6 received 1 TRX from F0, which proves it has the same operator",
            ),
          },
          {
            id: "e",
            label: t(
              "D0 からの送金がほぼ90秒ごとに続くのは、プログラムが送ったと疑う材料になる",
              "Transfers leaving D0 about every 90 seconds are a reason to suspect a program sent them",
            ),
          },
          {
            id: "f",
            label: t(
              "90秒の間隔から、操作者がどこの誰かまで分かる",
              "The 90-second interval tells us who the operator is and where they are",
            ),
          },
          {
            id: "g",
            label: t(
              "W9 はナギサから直接 KUSD を受けたので、仲間に入る",
              "W9 received KUSD directly from Nagisa, so it belongs to the group",
            ),
          },
          {
            id: "h",
            label: t(
              "この集まりの KUSD は、T+01:10 の時点で C0 と W4 に残っている",
              "At T+01:10, the group’s KUSD sits at C0 and W4",
            ),
          },
        ],
        answer: ["b", "c", "e", "h"],
      },
    ],
    hints: [
      t(
        "「疑う材料になる」と「断定できる」は違います。文の終わりまで読んでください。",
        "“A reason to suspect” is different from “proves”. Read each statement to the end.",
      ),
      t(
        "D0 の送金の時刻を順に引き算すると、間隔が出ます。C0 への送り主は、グラフで C0 を選ぶと一覧になります。",
        "Subtract the times of D0’s transfers in order to get the intervals. Select C0 in the graph to list everyone who sent funds to it.",
      ),
    ],
    mistakes: [
      {
        when: "a",
        say: t(
          "C0 への送り主の中に、手がかりが1つしかないアドレスはありませんか。",
          "Among the senders to C0, is there one with only a single clue?",
        ),
      },
      {
        when: "d",
        say: t(
          "追跡デスクの決まりでは、手がかりはいくつ必要でしたか。",
          "How many clues does the tracing desk require?",
        ),
      },
    ],
  },
  explanation: {
    body: [
      t(
        "手がかりが3つそろったのは W1・W2・W5・W8、2つだったのは W4 と W10 です。W5 だけは 1 TRX の送り主が違いました。1つの条件だけで探すと、こうした枝を落とします。",
        "W1, W2, W5 and W8 had all three clues. W4 and W10 had two. W5 got its 1 TRX from someone else, and a search on a single condition would have missed that branch.",
      ),
      t(
        "反対に、共用のサービスを入れると、無関係な人まで巻き込みます。W3 の先は交換のイベントを読まないと追えないので、別の担当へ渡します。「2つ以上」はこのデスクの決まりで、法則ではありません。W6 と W7 は、仲間と断定せずに監視だけを続けます。",
        "On the other hand, adding a shared service drags in people who have nothing to do with it. Tracing beyond W3 means reading swap events, so it goes to another desk. “Two or more” is this desk’s rule, not a law. W6 and W7 stay on the watch list without being called part of the group.",
      ),
      t(
        "凍結を頼めるのは、W4 の 680,000 KUSD と C0 の 4,425,000 KUSD、合わせて 5,105,000 KUSD です。C0 が次に動けば、頼む相手が変わります。",
        "A freeze could cover 680,000 KUSD at W4 and 4,425,000 KUSD at C0, or 5,105,000 KUSD in total. Once C0 moves, you will have to ask someone else.",
      ),
    ],
    real: t(
      "Chainalysis は、実際の事件の Tron 上で、多くのアドレスがちょうど 1 TRX を受けてから本体の資金を受け、次へ送る動きを報告しています。Elliptic は、1つの分配用ウォレットが 51時間に1,113回送金したと報告しています。",
      "On Tron in the real case, Chainalysis describes many addresses that received exactly 1 TRX, then the main funds, then passed them on. Elliptic reports one distribution wallet that made 1,113 transfers in 51 hours.",
    ),
    sources: [SOURCES.chainalysisFindings, SOURCES.ellipticLaundering],
  },
};

// ---- 4. ブリッジと取引所の入金アドレス ----

const BRIDGE_CODE = `contract HashiBridge {
  uint256 nonce;  // 通し番号 / running number

  event Locked(uint256 nonce, address sender, uint256 amount, uint256 toChain);
  event Released(uint256 id, address recipient, uint256 amount);

  // 送り元のチェーンで動く / runs on the source chain
  function lock(uint256 amount, uint256 toChain) external {
    KUSD.transferFrom(msg.sender, address(this), amount);
    nonce += 1;
    emit Locked(nonce, msg.sender, amount, toChain);
  }

  // 受け取り先のチェーンで動く / runs on the destination chain
  function release(uint256 fromChain, uint256 n, address recipient, uint256 amount)
    external onlyRelayer
  {
    uint256 id = fromChain * 1000000 + n;
    uint256 fee = amount * 5 / 10000;
    KUSD.transfer(recipient, amount - fee);
    emit Released(id, recipient, amount - fee);
  }
}`;

const lockedRow = (nonce, time, sender, amount, chain) => ({
  id: String(nonce),
  cells: [mono(String(nonce)), mono(time), mono(sender), mono(amount), mono(String(chain))],
});
const releasedRow = (id, time, recipient, amount) => ({
  id: String(id),
  cells: [mono(String(id)), mono(time), mono(recipient), mono(amount)],
});

const evmNode = (id, at, kind, facts) => ({
  id,
  at,
  kind,
  address: `0x-FAKE-${id.toLowerCase()}`,
  facts,
});
const plainFacts = (first, peers) => [
  { label: t("最初の利用", "First used"), value: text(first) },
  { label: t("取引相手の数", "Counterparties"), value: text(peers) },
];

const evmGraph = {
  id: "evm-graph",
  kind: "graph",
  title: t("受け取り側のグラフ", "Destination graph"),
  lead: t(
    "ブリッジを出たあとの、Ethereum 型チェーンの送金です。どの受取先が C0 の続きかは、ログで確かめてください。",
    "Transfers on the Ethereum-type chain after the bridge. Use the logs to find which recipients continue from C0.",
  ),
  unit: "KUSD",
  digits: 1,
  open: true,
  nodes: [
    evmNode("BRIDGE", [0, 3], "contract", [
      { label: t("名札", "Label"), value: t("HASHI ブリッジ", "HASHI bridge") },
    ]),
    evmNode("E1", [1, 0], "address", plainFacts(t("88日前", "88 days ago"), 12)),
    evmNode("E2", [1, 1], "address", plainFacts("T+01:26", 2)),
    evmNode("E3", [1, 2], "address", plainFacts(t("15日前", "15 days ago"), 6)),
    evmNode("E4", [1, 3], "address", plainFacts(t("230日前", "230 days ago"), 31)),
    evmNode("E5", [1, 4], "address", plainFacts("T+01:27", 2)),
    evmNode("E6", [1, 5], "address", plainFacts("T+01:29", 2)),
    evmNode("E7", [1, 6], "address", plainFacts(t("9日前", "9 days ago"), 4)),
    evmNode("G0", [2, 3.5], "address", plainFacts("T+01:33", 6)),
    evmNode("Q1", [3, 1], "address", plainFacts("T+02:05", 1)),
    evmNode("Q2", [3, 3.5], "address", [
      ...plainFacts(t("214日前", "214 days ago"), 9),
      {
        label: t("送金先", "Sends to"),
        value: t("これまで M1 だけ（36回）", "Only M1 so far (36 times)"),
      },
      { label: t("手数料の出どころ", "Fees paid by"), value: mono("M1") },
    ]),
    evmNode("Q3", [3, 5], "address", [
      ...plainFacts(t("3日前", "3 days ago"), 7),
      {
        label: t("送金先", "Sends to"),
        value: t("M1 を含む5つのアドレス", "Five addresses, including M1"),
      },
      {
        label: t("手数料の出どころ", "Fees paid by"),
        value: t("自分の残高", "Its own balance"),
      },
    ]),
    evmNode("M1", [4, 3], "service", [
      {
        label: t("持ち主", "Owner"),
        value: t("ミナト取引所のホットウォレット", "Minato Exchange hot wallet"),
      },
    ]),
    evmNode("Z2", [4, 5], "address", plainFacts("T+02:11", 1)),
  ],
  edges: [
    tronEdge("T+01:24:30", "BRIDGE", "E1", 1999000),
    tronEdge("T+01:26:02", "BRIDGE", "E2", 1999000),
    tronEdge("T+01:26:40", "BRIDGE", "E3", 1599200),
    tronEdge("T+01:26:45", "BRIDGE", "E4", 899550),
    tronEdge("T+01:27:30", "BRIDGE", "E5", 1599200),
    tronEdge("T+01:29:00", "BRIDGE", "E6", 824587.5),
    tronEdge("T+01:29:30", "BRIDGE", "E7", 824587.5),
    tronEdge("T+01:33:00", "E2", "G0", 1999000),
    tronEdge("T+01:34:20", "E5", "G0", 1599200),
    tronEdge("T+01:35:40", "E6", "G0", 824587.5),
    tronEdge("T+01:50:00", "E1", "M1", 1999000),
    tronEdge("T+02:01:00", "G0", "Q2", 1200000),
    tronEdge("T+02:05:00", "G0", "Q1", 1000000),
    tronEdge("T+02:10:00", "G0", "Q3", 900000),
    tronEdge("T+02:04:00", "Q2", "M1", 1200000),
    tronEdge("T+02:11:00", "Q3", "Z2", 500000),
    tronEdge("T+02:12:00", "Q3", "M1", 100000),
  ],
};

const bridgeCheckpoint = {
  id: "bridge",
  viewpoint: "contract",
  time: "T+02:20",
  teaches: ["bridge", "deposit"],
  title: t("ブリッジの向こう側で見つけ直す", "Pick up the trail on the other side of the bridge"),
  story: [
    t(
      "凍結を頼んでいるあいだに、C0 の 4,425,000 KUSD が HASHI ブリッジ（架空）へ入りました。ブリッジは、あるチェーンで資産を預かり、別のチェーンで同じ種類の資産を渡すサービスです。",
      "While the freeze was being requested, C0 moved its 4,425,000 KUSD into the HASHI bridge (fictional). A bridge takes an asset on one chain and hands out the same kind of asset on another.",
    ),
    t(
      "渡った先では、アドレスも額も変わります。似た額の受け取りがいくつもあるので、額だけでは決められません。コードから番号と手数料の決まりを読み、行き先を見つけてください。",
      "On the other side, both the address and the amount are different. Several receipts look alike, so amounts alone will not do. Read the rules for the number and the fee in the code, and find where the money went.",
    ),
  ],
  views: [
    {
      id: "locked",
      kind: "table",
      title: t("預かりの記録", "Locked log"),
      lead: t(
        "Tron 型チェーン（チェーン番号 2）で残った Locked イベントです。Ethereum 型チェーンの番号は 1 です。",
        "Locked events recorded on the Tron-type chain (chain number 2). The Ethereum-type chain is number 1.",
      ),
      columns: [
        t("nonce", "nonce"),
        t("時刻", "Time"),
        t("sender", "sender"),
        t("amount（KUSD）", "amount (KUSD)"),
        t("toChain", "toChain"),
      ],
      rows: [
        lockedRow(4416, "T+01:18:40", "Z8", "2,000,000", 1),
        lockedRow(4417, "T+01:20:05", "C0", "2,000,000", 1),
        lockedRow(4418, "T+01:20:50", "Z9", "900,000", 1),
        lockedRow(4419, "T+01:21:35", "C0", "1,600,000", 1),
        lockedRow(4420, "T+01:23:05", "C0", "825,000", 1),
        lockedRow(4421, "T+01:24:10", "Z8", "825,000", 4),
      ],
    },
    {
      id: "released",
      kind: "table",
      title: t("渡した記録", "Released log"),
      lead: t(
        "Ethereum 型チェーンで残った Released イベントです。ほかのチェーンから来た分も混ざっています。",
        "Released events recorded on the Ethereum-type chain. Transfers that came from other chains are mixed in.",
      ),
      columns: [
        t("id", "id"),
        t("時刻", "Time"),
        t("recipient", "recipient"),
        t("amount（KUSD）", "amount (KUSD)"),
      ],
      rows: [
        releasedRow(2004416, "T+01:24:30", "E1", "1,999,000"),
        releasedRow(2004417, "T+01:26:02", "E2", "1,999,000"),
        releasedRow(3004419, "T+01:26:40", "E3", "1,599,200"),
        releasedRow(2004418, "T+01:26:45", "E4", "899,550"),
        releasedRow(2004419, "T+01:27:30", "E5", "1,599,200"),
        releasedRow(2004420, "T+01:29:00", "E6", "824,587.5"),
        releasedRow(3004420, "T+01:29:30", "E7", "824,587.5"),
      ],
    },
    {
      id: "bridge-code",
      kind: "code",
      title: t("ブリッジのコード", "Bridge code"),
      lead: t(
        "HASHI ブリッジの、番号と手数料を決めている部分です。",
        "The part of the HASHI bridge that decides the number and the fee.",
      ),
      code: BRIDGE_CODE,
    },
    evmGraph,
    {
      id: "bridge-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("nonce", "nonce"),
          text: t(
            "1つずつ増える通し番号です。同じ番号は二度使われません。",
            "A running number that goes up by one. The same number is never used twice.",
          ),
        },
        {
          term: t("番号の例", "An example of the number"),
          text: t(
            "チェーン番号 7 から nonce 25 で送ると、id は 7 × 1,000,000 + 25 = 7000025 になります。",
            "A transfer from chain 7 with nonce 25 gets the id 7 × 1,000,000 + 25 = 7000025.",
          ),
        },
        {
          term: t("手数料の例", "An example of the fee"),
          text: t(
            "10,000 KUSD を送ると、手数料は 10,000 × 5 ÷ 10,000 = 5 KUSD。受取額は 9,995 KUSD です。",
            "If you send 10,000 KUSD, the fee is 10,000 × 5 ÷ 10,000 = 5 KUSD, and 9,995 KUSD arrives.",
          ),
        },
        {
          term: t("入金アドレス", "Deposit address"),
          text: t(
            "取引所が利用者ごとに割り当てる受取口です。入った資金は、取引所がまとめて自分のホットウォレットへ移します。手数料も取引所が出します。",
            "An inbox an exchange assigns to each customer. The exchange sweeps what arrives into its own hot wallet and pays the fee itself.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "C0 から渡った資金を、受け取り側のチェーンで特定してください。",
      "Identify the funds from C0 on the destination chain.",
    ),
    parts: [
      {
        id: "landing",
        type: "fields",
        fields: [
          {
            id: "recipient",
            kind: "text",
            label: t(
              "C0 が預けた 1,600,000 KUSD を受け取ったアドレス",
              "Address that received the 1,600,000 KUSD locked by C0",
            ),
            example: t("例：E1", "e.g. E1"),
            accept: ["E5"],
            candidates: ["E1", "E2", "E3", "E4", "E5", "E6", "E7"],
          },
          {
            id: "total",
            kind: "number",
            label: t(
              "C0 が預けた3件の、受け取り側での合計",
              "Total that arrived for the three transfers locked by C0",
            ),
            unit: "KUSD",
            example: t("例：12,345.5", "e.g. 12,345.5"),
            answer: 4422787.5,
          },
          {
            id: "deposit",
            kind: "text",
            label: t(
              "ミナト取引所が利用者に割り当てた入金アドレスと考えられるもの",
              "Address that is likely a deposit address Minato Exchange assigned to a customer",
            ),
            example: t("例：G0", "e.g. G0"),
            accept: ["Q2"],
            candidates: ["E1", "E3", "E4", "E7", "G0", "Q1", "Q2", "Q3", "M1", "Z2"],
          },
        ],
      },
    ],
    hints: [
      t(
        "コードの release を読みます。id は「送り元のチェーン番号」と「nonce」から作られます。額が同じ2件も、id なら区別できます。",
        "Read release in the code. The id is built from the source chain number and the nonce, so it separates two receipts with the same amount.",
      ),
      t(
        "Tron 型のチェーン番号は 2 です。C0 の nonce を 2 × 1,000,000 に足して、同じ id を「渡した記録」から探します。受け取り側の額は、手数料が引かれたあとの額です。",
        "The Tron-type chain is number 2. Add C0’s nonce to 2 × 1,000,000 and look for that id in the Released log. The amounts there already have the fee taken off.",
      ),
      t(
        "入金アドレスは、集まった資金を取引所へ送るだけの動きをします。Q1・Q2・Q3 を開き、送金先と、手数料を誰が出しているかを比べてください。",
        "A deposit address does nothing but pass what arrives on to the exchange. Open Q1, Q2 and Q3 and compare where they send funds and who pays their fees.",
      ),
    ],
    mistakes: [
      {
        when: "recipient=e3",
        say: t(
          "額は合っています。id の先頭の数字は、どのチェーンから来たことを示しているでしょうか。",
          "The amount matches. Which chain does the first digit of the id say it came from?",
        ),
      },
      {
        when: "total=4425000",
        say: t(
          "それは預けた側の合計です。受け取り側では、手数料が引かれています。",
          "That is the total that was locked. On the receiving side the fee has been taken off.",
        ),
      },
      {
        when: "deposit=m1",
        say: t(
          "そのアドレスは、取引所が全員の資金を集めるホットウォレットです。利用者ごとの受取口を探してください。",
          "That address is the hot wallet where the exchange gathers everyone’s funds. Look for the inbox of a single customer.",
        ),
      },
      {
        when: "deposit=q3",
        say: t(
          "送金先が1つだけかどうかを確かめてください。",
          "Check whether it sends funds to one place only.",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "ミナト取引所へ照会を送る前に、記録から言えることだけを、すべて選んでください。",
      "Before you write to Minato Exchange, select every statement the records support, and nothing else.",
    ),
    parts: [
      {
        id: "claims",
        type: "select",
        options: [
          {
            id: "a",
            label: t(
              "id 2004419 は、チェーン 2 の nonce 4419 の送金に対応する",
              "Id 2004419 corresponds to the transfer with nonce 4419 on chain 2",
            ),
          },
          {
            id: "b",
            label: t(
              "1,599,200 KUSD の受け取りが2件あるので、どちらが C0 の分かは決められない",
              "There are two receipts of 1,599,200 KUSD, so we cannot tell which one is C0’s",
            ),
          },
          {
            id: "c",
            label: t(
              "受け取り額が少し小さいのは、0.05% の手数料が引かれたからだ",
              "The amounts received are slightly smaller because a 0.05% fee was taken",
            ),
          },
          {
            id: "d",
            label: t(
              "Q2 に入金があったので、ミナト取引所も犯行に関わっている",
              "Because Q2 received funds, Minato Exchange took part in the crime",
            ),
          },
          {
            id: "e",
            label: t(
              "E2・E5・E6 が同じ G0 へ全額を送ったことは、同じ操作者だと考える材料になる",
              "E2, E5 and E6 each sent everything to the same G0, which is a reason to think they share an operator",
            ),
          },
          {
            id: "f",
            label: t(
              "ブリッジを渡ると、元のチェーンの記録は消える",
              "Crossing the bridge erases the records on the original chain",
            ),
          },
          {
            id: "g",
            label: t(
              "Q2 を使う利用者が誰かは、ミナト取引所に照会しないと分からない",
              "Only an inquiry to Minato Exchange can tell us which customer uses Q2",
            ),
          },
          {
            id: "h",
            label: t(
              "M1 へ送ったことがあるので、Q3 も入金アドレスだ",
              "Q3 has sent funds to M1, so it is a deposit address too",
            ),
          },
        ],
        answer: ["a", "c", "e", "g"],
      },
    ],
    hints: [
      t(
        "「〜したことがある」だけの手がかりと、「いつも〜だけをしている」手がかりを分けて読みます。",
        "Separate “it has done this once” from “this is the only thing it ever does”.",
      ),
      t(
        "チェーンの記録で分かるのは、アドレスの動きまでです。人の名前や、取引所が事情を知っていたかどうかは、記録のどこに書かれているでしょうか。",
        "On-chain records show what addresses did. Where in the records would you find a person’s name, or whether the exchange knew what was going on?",
      ),
    ],
    mistakes: [
      {
        when: "d",
        say: t(
          "取引所は、利用者が送ってきた資金を受け取る側です。受け取っただけで何が言えるでしょうか。",
          "An exchange is on the receiving end of what its customers send. What does receiving alone tell you?",
        ),
      },
      {
        when: "b",
        say: t("2件の id を、桁ごとに比べてください。", "Compare the two ids digit by digit."),
      },
    ],
  },
  explanation: {
    body: [
      t(
        "id は 2 × 1,000,000 + 4419 = 2004419 なので、1,600,000 KUSD は E5 へ渡りました。同じ額を受けた E3 は、id が 3 で始まり、別のチェーンから来た他人の送金です。",
        "The id is 2 × 1,000,000 + 4419 = 2004419, so the 1,600,000 KUSD went to E5. E3 received the same amount, but its id starts with 3: someone else’s transfer from another chain.",
      ),
      t(
        "受け取り側の合計は 1,999,000 + 1,599,200 + 824,587.5 = 4,422,787.5 KUSD。3件とも G0 に集まり、1,200,000 KUSD が Q2 を通ってミナト取引所へ入りました。",
        "What arrived is 1,999,000 + 1,599,200 + 824,587.5 = 4,422,787.5 KUSD. All three gathered at G0, and 1,200,000 KUSD went through Q2 into Minato Exchange.",
      ),
      t(
        "Q2 は M1 にしか送らず、手数料も M1 が出しています。利用者ごとの入金アドレスに合う動きです。本人確認の記録を持つのは取引所だけなので、送金の一覧と根拠を添えて、口座の保留と照会を頼みます。",
        "Q2 only ever sends to M1, and M1 pays its fees. That fits a deposit address for one customer. Only the exchange holds the identity records, so send it the list of transfers with your reasoning and ask it to hold the account and look into it.",
      ),
    ],
    real: t(
      "Elliptic によると、実際の事件でも Tron の資金の多くがブリッジを通り、ほとんどが Ethereum 上の ETH として受け取られました。FBI は、公表したアドレスに関わる取引を止めるよう、取引所やブリッジに呼びかけています。",
      "Elliptic reports that in the real case, too, much of the money on Tron went through bridges and almost all of it was paid out as ETH on Ethereum. The FBI has asked exchanges and bridges to block transactions tied to the addresses it published.",
    ),
    sources: [SOURCES.ellipticLaundering, SOURCES.fbiBinance],
  },
};

// ---- 5. 侵入の足あとと ATT&CK ----

const row = (id, ...cells) => ({ id, cells: cells.map(text) });
const technique = (id, path, name, description) => ({
  id,
  label: mono(`${id} ${name}`),
  description,
  url: `https://attack.mitre.org/techniques/${path}/`,
});

const TECHNIQUES = [
  technique(
    "T1566.003",
    "T1566/003",
    "Spearphishing via Service",
    t(
      "メール以外のサービスのメッセージで、相手を選んで罠を送る",
      "Send a targeted lure through a service other than email",
    ),
  ),
  technique(
    "T1204.002",
    "T1204/002",
    "User Execution: Malicious File",
    t("罠のファイルを、利用者自身に開かせる", "Get the user to open a malicious file themselves"),
  ),
  technique(
    "T1036.005",
    "T1036/005",
    "Match Legitimate Resource Name or Location",
    t(
      "本物に似た名前や置き場所を使い、紛れ込ませる",
      "Blend in by using a name or location that looks genuine",
    ),
  ),
  technique(
    "T1071.001",
    "T1071/001",
    "Web Protocols",
    t(
      "ふつうの Web 通信に見せかけて、外の指示役とやり取りする",
      "Talk to the controller outside through what looks like normal web traffic",
    ),
  ),
  technique(
    "T1528",
    "T1528",
    "Steal Application Access Token",
    t(
      "プログラムが使う認証用のトークンを盗む",
      "Steal the token a program uses to prove who it is",
    ),
  ),
  technique(
    "T1657",
    "T1657",
    "Financial Theft",
    t("金銭や資産を奪う", "Take money or other assets"),
  ),
  technique(
    "T1486",
    "T1486",
    "Data Encrypted for Impact",
    t("データを暗号化して、使えなくする", "Encrypt data so that its owner can no longer use it"),
  ),
  technique(
    "T1498",
    "T1498",
    "Network Denial of Service",
    t(
      "大量の通信を送り、サービスを使えなくする",
      "Flood a service with traffic until it stops responding",
    ),
  ),
  technique(
    "T1110",
    "T1110",
    "Brute Force",
    t("パスワードを次々に試して当てる", "Try passwords one after another until one works"),
  ),
];

const intrusionCheckpoint = {
  id: "intrusion",
  viewpoint: "infrastructure",
  time: "T+02:40",
  teaches: ["infrastructure"],
  title: t("署名を頼んだのは誰か", "Who asked for the signatures?"),
  story: [
    t(
      "資金の行き先は見えてきました。次は入口です。X1 への許可も 120 BTC の送金も、ナギサの署名サービスが正しく署名していました。では、誰が署名を頼んだのでしょうか。",
      "You can now see where the money went. Next is the way in. Nagisa’s signing service correctly signed both the permission for X1 and the 120 BTC transfer. So who asked it to?",
    ),
    t(
      "社内の4つの記録をさかのぼり、侵入の道すじを組み立ててください。",
      "Work backwards through four internal records and rebuild the path of the intrusion.",
    ),
  ],
  views: [
    {
      id: "signing-log",
      kind: "table",
      title: t("署名の記録", "Signing log"),
      lead: t(
        "署名サービスへの依頼です。ふつうの出金には、出金システムが付けた出金 ID があります。",
        "Requests to the signing service. A normal withdrawal carries an ID given by the withdrawal system.",
      ),
      columns: [
        t("時刻", "Time"),
        t("頼んだプログラム", "Requested by"),
        t("出金 ID", "Withdrawal ID"),
        t("内容", "Content"),
      ],
      rows: [
        row("s1", "T−00:40", "payout-api", "W-88120", "KUSD transfer(U1, 1,200)"),
        row(
          "s2",
          "T+00:00",
          "sign-helper",
          t("なし", "None"),
          t("120 BTC を K0 へ", "120 BTC to K0"),
        ),
        row("s3", "T+00:01", "sign-helper", t("なし", "None"), "KUSD approve(X1, 9,000,000)"),
        row("s4", "T+00:08", "payout-api", "PAY-207", "KUSD approve(PAY, 50,000)"),
        row("s5", "T+00:12", "payout-api", "W-88121", "KUSD transfer(W9, 800)"),
      ],
    },
    {
      id: "deploy-log",
      kind: "table",
      title: t("デプロイの記録", "Deploy log"),
      lead: t(
        "本番にプログラムを置いた記録です。ふだんは専用の CI サーバー（自動で配置する機械）だけが行います。",
        "Records of programs placed in production. Normally only the dedicated CI servers, machines that deploy automatically, do this.",
      ),
      columns: [
        t("時刻", "Time"),
        t("使われたトークン", "Token used"),
        t("使った端末", "Used from"),
        t("内容", "Action"),
      ],
      rows: [
        row(
          "c1",
          "T−26:00",
          "deploy-bot",
          "ci-runner-02",
          t("payout-api を更新", "Update payout-api"),
        ),
        row("c2", "T−09:00", "backup-bot", "ci-runner-01", t("定例バックアップ", "Regular backup")),
        row(
          "c3",
          "T−05:10",
          "deploy-bot",
          "dev-17",
          t(
            "署名用のネットワークに sign-helper を新しく配置",
            "Place a new program, sign-helper, in the signing network",
          ),
        ),
        row(
          "c4",
          "T−02:00",
          "deploy-bot",
          "ci-runner-02",
          t("status の表示を更新", "Update the status page"),
        ),
      ],
    },
    {
      id: "endpoint-log",
      kind: "table",
      title: t("PC の記録", "Endpoint log"),
      lead: t(
        "dev- で始まるのは、開発者が使う会社の PC です。",
        "Names starting with dev- are company PCs used by developers.",
      ),
      columns: [
        t("時刻", "Time"),
        t("端末", "Device"),
        t("プログラム", "Program"),
        t("したこと", "What it did"),
      ],
      rows: [
        row(
          "e1",
          "T−71:30",
          "dev-08",
          "package-manager",
          t("開発用の部品を更新", "Update development packages"),
        ),
        row(
          "e2",
          "T−47:20",
          "dev-17",
          "browser",
          t("assignment.zip を保存", "Save assignment.zip"),
        ),
        row(
          "e3",
          "T−47:12",
          "dev-17",
          "setup.sh",
          t(
            "利用者が実行。新しい常駐プログラムを登録",
            "Run by the user; registers a new background program",
          ),
        ),
        row(
          "e4",
          "T−47:10",
          "dev-17",
          "nagisa-updater",
          t("外への通信を開始", "Start talking to the outside"),
        ),
        row("e5", "T−30:00", "dev-03", "editor", t("拡張機能を更新", "Update an extension")),
        row(
          "e6",
          "T−08:30",
          "dev-17",
          "nagisa-updater",
          t(
            "デプロイ設定を読み取り。deploy-bot のトークンを含む",
            "Read the deploy settings, which contain the deploy-bot token",
          ),
        ),
      ],
    },
    {
      id: "network-log",
      kind: "table",
      title: t("通信の記録", "Network log"),
      lead: t(
        "会社の PC から外への通信を、T+00:00 までまとめたものです。",
        "Traffic from company PCs to the outside, summed up to T+00:00.",
      ),
      columns: [
        t("端末", "Device"),
        t("プログラム", "Program"),
        t("通信先", "Destination"),
        t("間隔と回数", "Interval and count"),
        t("初めて見た日", "First seen"),
      ],
      rows: [
        row(
          "n1",
          t("全40台", "All 40 PCs"),
          "nagisa-agent",
          "status.nagisa.example",
          t("600秒ごと", "Every 600 s"),
          t("380日前", "380 days ago"),
        ),
        row(
          "n2",
          t("全40台", "All 40 PCs"),
          "editor",
          "telemetry.editor.example",
          t("300秒ごと", "Every 300 s"),
          t("210日前", "210 days ago"),
        ),
        row(
          "n3",
          "dev-17",
          "browser",
          "kadai-review.example",
          t("2回だけ", "Twice only"),
          t("2日前", "2 days ago"),
        ),
        row(
          "n4",
          "dev-17",
          "nagisa-updater",
          "nagisa-status.example",
          t("300秒ごと、566回", "Every 300 s, 566 times"),
          t("2日前", "2 days ago"),
        ),
        row(
          "n5",
          "dev-03, dev-08, dev-17",
          "package-manager",
          "mirror.packages.example",
          t("不規則", "Irregular"),
          t("400日前", "400 days ago"),
        ),
        row(
          "n6",
          "dev-22",
          "chat",
          "files.chat.example",
          t("不規則", "Irregular"),
          t("95日前", "95 days ago"),
        ),
      ],
    },
    {
      id: "message",
      kind: "cards",
      title: t("届いたメッセージ", "The message"),
      cards: [
        {
          title: t(
            "9日前、求人サービスで dev-17 の利用者に届いたもの",
            "Sent to the user of dev-17 through a job site, 9 days ago",
          ),
          text: t(
            "「ウォレット運用エンジニアの選考にお進みいただけます。短い課題を kadai-review.example に置きました。ふだんお使いの開発環境で動かして、結果を教えてください。」",
            "“You have been moved forward for our wallet operations role. A short assignment is waiting at kadai-review.example. Please run it in your usual development environment and tell us the result.”",
          ),
        },
      ],
    },
    {
      id: "intrusion-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("ドメイン", "Domain"),
          text: t(
            "通信先の名前です。右端から読みます。status.nagisa.example は nagisa.example の持ち主のものですが、nagisa-status.example は別のドメインで、だれでも登録できます。",
            "The name of a destination, read from the right. status.nagisa.example belongs to the owner of nagisa.example, but nagisa-status.example is a separate domain that anyone could register.",
          ),
        },
        {
          term: t("トークン", "Token (for access)"),
          text: t(
            "プログラムが「自分は許可を受けている」と示すための合言葉です。KUSD のようなトークンとは別のものです。",
            "A secret string a program presents to show that it is allowed in. It is unrelated to tokens such as KUSD.",
          ),
        },
        {
          term: t("ATT&CK", "ATT&CK"),
          text: t(
            "MITRE が公開している、攻撃の手口の分類表です。番号で呼ぶと、組織が違っても同じ手口の話だと分かります。",
            "A public catalog of attack techniques kept by MITRE. Using its numbers lets different organizations know they mean the same technique.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "署名の記録からさかのぼって、侵入に使われたものを書いてください。",
      "Work back from the signing log and name what the intrusion used.",
    ),
    parts: [
      {
        id: "path",
        type: "fields",
        fields: [
          {
            id: "requester",
            kind: "text",
            label: t(
              "出金 ID のない署名を頼んだプログラム",
              "Program that asked for signatures without a withdrawal ID",
            ),
            example: t("例：payout-api", "e.g. payout-api"),
            accept: ["sign-helper"],
            candidates: ["payout-api", "sign-helper"],
          },
          {
            id: "token",
            kind: "text",
            label: t(
              "それを配置するのに使われたトークンの名前",
              "Name of the token used to deploy it",
            ),
            example: t("例：backup-bot", "e.g. backup-bot"),
            accept: ["deploy-bot"],
            candidates: ["deploy-bot", "backup-bot"],
          },
          {
            id: "program",
            kind: "text",
            label: t(
              "トークンを読み取った常駐プログラム",
              "Background program that read the token",
            ),
            example: t("例：editor", "e.g. editor"),
            accept: ["nagisa-updater"],
            candidates: [
              "nagisa-updater",
              "nagisa-agent",
              "editor",
              "browser",
              "package-manager",
              "setup.sh",
              "chat",
            ],
          },
          {
            id: "domain",
            kind: "text",
            label: t(
              "そのプログラムが決まった間隔で通信していた相手のドメイン",
              "Domain that program contacted at a fixed interval",
            ),
            example: t("例：files.chat.example", "e.g. files.chat.example"),
            accept: ["nagisa-status.example"],
            candidates: [
              "status.nagisa.example",
              "telemetry.editor.example",
              "kadai-review.example",
              "nagisa-status.example",
              "mirror.packages.example",
              "files.chat.example",
            ],
          },
        ],
      },
    ],
    hints: [
      t(
        "いちばん新しい異変から始めます。署名の記録で、出金 ID が空の行を頼んだのは誰でしょうか。その名前を、次はデプロイの記録で探します。",
        "Start from the latest anomaly. In the signing log, who made the requests with no withdrawal ID? Look for that name in the deploy log next.",
      ),
      t(
        "ふだんと違うところを探します。例：いつも A だけが使う鍵を B が使っていたら、B で何が起きたかを調べます。デプロイの記録では、端末の欄を縦に見比べてください。",
        "Look for what differs from normal. Example: if a key only A ever uses turns up in B’s hands, find out what happened at B. In the deploy log, compare the device column from top to bottom.",
      ),
      t(
        "dev-17 の行だけを PC の記録で読み、時刻の順に並べます。似た名前の通信先は、右端から「.example のひとつ左」を比べて区別します。",
        "Read only the dev-17 rows in the endpoint log, in time order. To separate similar destinations, read from the right and compare the word just before .example.",
      ),
    ],
    mistakes: [
      {
        when: "domain=status.nagisa.example",
        say: t(
          "それはナギサ自身のドメインで、全部の PC が使っています。似た名前がもう1つあります。",
          "That domain belongs to Nagisa and every PC uses it. There is another one with a similar name.",
        ),
      },
      {
        when: "domain=telemetry.editor.example",
        say: t(
          "間隔は同じですが、使っている端末の数と、初めて見た日はどうでしょうか。",
          "The interval is the same. What about the number of devices and the date it was first seen?",
        ),
      },
      {
        when: "domain=kadai-review.example",
        say: t(
          "それは課題を受け取った場所です。くり返し通信していた相手を探してください。",
          "That is where the assignment came from. Look for the destination that was contacted again and again.",
        ),
      },
      {
        when: "program=setup.sh",
        say: t(
          "setup.sh は最初に1度だけ動きました。そのあとに残ったものは何でしょうか。",
          "setup.sh ran once at the start. What did it leave behind?",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "ほかの取引所にも伝わるように、見つけた事実を ATT&CK の技法に対応させてください。使わない技法もあります。",
      "Map each finding to an ATT&CK technique so that other exchanges can act on it. Some techniques are not used.",
    ),
    parts: [
      {
        id: "mapping",
        type: "match",
        options: TECHNIQUES,
        items: [
          {
            id: "lure",
            label: t(
              "求人サービスのメッセージで、課題の場所を知らせてきた",
              "A message on a job site pointed to the assignment",
            ),
            answer: "T1566.003",
          },
          {
            id: "run",
            label: t(
              "dev-17 の利用者が、自分で setup.sh を動かした",
              "The user of dev-17 ran setup.sh themselves",
            ),
            answer: "T1204.002",
          },
          {
            id: "name",
            label: t(
              "社内の更新プログラムのような「nagisa-updater」という名前を付けた",
              "The program was named “nagisa-updater”, like an in-house updater",
            ),
            answer: "T1036.005",
          },
          {
            id: "beacon",
            label: t(
              "HTTPS で300秒ごとに nagisa-status.example と通信した",
              "It contacted nagisa-status.example over HTTPS every 300 seconds",
            ),
            answer: "T1071.001",
          },
          {
            id: "token",
            label: t(
              "PC に置かれた設定から、deploy-bot のトークンを持ち出した",
              "It took the deploy-bot token from settings stored on the PC",
            ),
            answer: "T1528",
          },
          {
            id: "loss",
            label: t(
              "署名を得て、BTC と KUSD を外へ送った",
              "It obtained signatures and sent BTC and KUSD out",
            ),
            answer: "T1657",
          },
        ],
      },
    ],
    hints: [
      t(
        "先に、事実を「誰が・何を使って・何をした」に短く言い換えます。それから、技法の説明と見比べてください。",
        "First restate each finding as who did what, using what. Then compare it with the description of each technique.",
      ),
      t(
        "例：「社員のパスワードを1万回試した」なら、説明が「次々に試して当てる」の T1110 です。同じように、説明の動詞（送る・開かせる・紛れ込ませる・やり取りする・盗む・奪う）で選びます。",
        "Example: “tried a password 10,000 times” matches T1110, whose description says “try passwords one after another”. Choose by the verb in the same way: send, get someone to open, blend in, talk, steal, take.",
      ),
    ],
    mistakes: [],
  },
  explanation: {
    body: [
      t(
        "道すじは、課題のメッセージ → setup.sh → nagisa-updater → deploy-bot のトークン → sign-helper → 署名、の順でした。鍵は盗まれていません。正しい鍵を持つ署名サービスが、頼まれるまま署名しました。",
        "The path was: assignment message → setup.sh → nagisa-updater → deploy-bot token → sign-helper → signatures. No key was stolen. The signing service, holding the right key, signed what it was asked to sign.",
      ),
      t(
        "見つける機会は何度もありました。2日前から1台だけが通信していた新しいドメイン。CI サーバー以外から使われたトークン。出金 ID のない署名の依頼。どれも、ふだんとの違いとして記録に残っていました。",
        "There were several chances to notice. A new domain contacted by one PC for two days. A token used from somewhere other than a CI server. Signing requests without a withdrawal ID. Each one was on record as a departure from normal.",
      ),
      t(
        "通信の間隔だけを見ると、本物の editor も300秒ごとでした。端末の数と、初めて見た日を合わせて見ることで区別できます。",
        "Judged by interval alone, the genuine editor also called home every 300 seconds. The number of devices and the first-seen date are what set them apart.",
      ),
    ],
    real: t(
      "Binance の説明でも、入口は偽の採用面接と、罠を仕込んだ課題でした。FBI は 2026年12月に、暗号資産の会社の DevOps 担当者をねらう偽の採用面接について注意を呼びかけ、相手の会社を別の情報源で確かめること、社外の選考で渡されたコードを社員に実行させないことを勧めています。",
      "In Binance’s account, too, the way in was a fake job interview with a booby-trapped assignment. In December 2026 the FBI warned about fake interviews aimed at DevOps staff at crypto firms. It advises verifying the recruiter’s company through independent sources and not letting staff run code given to them in outside hiring.",
    ),
    sources: [
      SOURCES.bleepingInterview,
      SOURCES.chainalysisInterview,
      SOURCES.fbiInterview,
      SOURCES.attack,
    ],
  },
};

// ---- 6. 過去の事例と防御 ----

const control = (id, cost, covers, label, detail) => ({ id, cost, covers, label, detail });

const defenseCheckpoint = {
  id: "defense",
  viewpoint: "defense",
  time: "T+03:00",
  teaches: ["signing", "freezing"],
  title: t("次は、どこで止めるか", "Where will you stop it next time?"),
  story: [
    t(
      "3時間で、入口から出口まで見えました。朝の会議で、来月から動かす対策を決めます。使える人手は 11 です。全部はできません。",
      "In three hours you have seen everything from the way in to the way out. At the morning meeting you will choose the measures to start next month. You have 11 units of staff time, which is not enough for everything.",
    ),
    t(
      "この事件の5つの段階で、それぞれ少なくとも1つは止める手を持つように組んでください。聞こえのよい対策が、この事件で効いたとは限りません。",
      "Build a plan that has at least one way to stop the attack at each of its five stages. A measure that sounds good would not necessarily have worked here.",
    ),
  ],
  views: [
    {
      id: "stages",
      kind: "table",
      title: t("事件の5つの段階", "Five stages of the incident"),
      columns: [
        t("段階", "Stage"),
        t("この事件で起きたこと", "What happened here"),
        t("止めたいこと", "What to stop"),
      ],
      rows: [
        row(
          "entry",
          t("入口", "Way in"),
          t(
            "社外から届いた課題を、会社の PC で動かした",
            "An assignment from outside was run on a company PC",
          ),
          t(
            "外から来たコードが、社内の設定やトークンに触れること",
            "Outside code touching internal settings and tokens",
          ),
        ),
        row(
          "signing",
          t("署名", "Signing"),
          t(
            "出金システムを通らない依頼が、署名サービスに直接届いた",
            "Requests that never went through the withdrawal system reached the signing service directly",
          ),
          t(
            "出金の記録がない依頼に、署名すること",
            "Signing a request that has no withdrawal record",
          ),
        ),
        row(
          "permission",
          t("許可", "Permission"),
          t(
            "停止のあとも、X1 への許可がチェーンに残った",
            "The permission for X1 stayed on-chain after the pause",
          ),
          t(
            "知らない相手への許可が、残り続けること",
            "Permissions for unknown parties staying in place",
          ),
        ),
        row(
          "movement",
          t("移動中", "In transit"),
          t(
            "C0 の 4,425,000 KUSD が、凍結の前にブリッジへ入った",
            "C0 moved 4,425,000 KUSD into the bridge before the freeze",
          ),
          t(
            "凍結の依頼が、資金の動きに間に合わないこと",
            "Freeze requests arriving after the funds have moved",
          ),
        ),
        row(
          "exit",
          t("出口", "Way out"),
          t(
            "Q2 を通って、1,200,000 KUSD がミナト取引所へ入った",
            "1,200,000 KUSD entered Minato Exchange through Q2",
          ),
          t(
            "入金を受ける取引所が、何段も前の盗難に気づかないこと",
            "The receiving exchange missing a theft that happened many hops earlier",
          ),
        ),
      ],
    },
    {
      id: "cases",
      kind: "cards",
      real: true,
      title: t("過去の事例", "Past cases"),
      lead: t(
        "ここだけは実際の事件です。それぞれ、どこで判断を誤ったかを読み取ってください。",
        "These are real incidents. For each one, work out where the wrong call was made.",
      ),
      cards: [
        {
          title: t("Binance（2019年5月）", "Binance (May 2019)"),
          text: t(
            "多くの利用者の API キーや2段階認証のコードが盗まれました。攻撃者は無関係に見える複数の口座を使って機会を待ち、1回の取引で 7,000 BTC を出金しました。取引は、当時の検査を通る形に作られていました。",
            "Attackers collected API keys and 2FA codes from many users. They waited, acted through several seemingly independent accounts, and withdrew 7,000 BTC in one transaction built to pass the checks of the day.",
          ),
          sources: [SOURCES.binance2019],
        },
        {
          title: t("Ronin ブリッジ（2022年3月）", "Ronin bridge (March 2022)"),
          text: t(
            "資金を動かすには、9つの検証者のうち5つの承認が必要でした。攻撃者は5つ分の秘密鍵を手に入れ、必要な数をそろえました。",
            "Moving funds took approval from five of nine validators. The attacker obtained five of the private keys, exactly the number needed.",
          ),
          sources: [SOURCES.ellipticRonin],
        },
        {
          title: t("Bybit（2025年2月）", "Bybit (February 2025)"),
          text: t(
            "署名に使う Web 画面のプログラムが書き換えられ、署名の直前に中身が差し替えられました。担当者の画面には、いつもの取引が表示されていました。被害は約15億ドルです。",
            "The code behind the web page used for signing was altered, and the content was swapped just before signing. Staff saw an ordinary transaction on screen. The loss was about $1.5 billion.",
          ),
          sources: [SOURCES.nccBybit, SOURCES.fbiBybit],
        },
        {
          title: t("Binance（2026年10月）", "Binance (October 2026)"),
          text: t(
            "社内の署名サービスへの不正なアクセスが使われ、ふだんの出金手続きの外で送金が承認されました。Binance は調査の途中で、秘密鍵が漏れた証拠は見つかっていないと説明しました。",
            "Unauthorized access to an internal signing service was used to approve transfers outside the normal withdrawal process. While still investigating, Binance said it had found no evidence that a private key leaked.",
          ),
          sources: [SOURCES.bleepingInterview, SOURCES.bleepingLaptop],
        },
      ],
    },
    {
      id: "defense-terms",
      kind: "terms",
      title: t("ことば", "Terms"),
      terms: [
        {
          term: t("発行体", "Issuer"),
          text: t(
            "ステーブルコインを発行し、管理する会社です。特定のアドレスの残高を凍結できるものがあります。",
            "The company that issues and manages a stablecoin. Some issuers can freeze the balance of a given address.",
          ),
        },
        {
          term: t("検証者", "Validator"),
          text: t(
            "チェーンやブリッジの取引を確かめ、承認する役割の参加者です。",
            "A participant whose job is to check and approve transactions on a chain or a bridge.",
          ),
        },
        {
          term: t("API キー", "API key"),
          text: t(
            "プログラムから口座を操作するための合言葉です。",
            "A secret string that lets a program operate an account.",
          ),
        },
      ],
    },
  ],
  check: {
    prompt: t(
      "人手の合計を 11 以内に収め、5つの段階のすべてに、この事件で効いたはずの対策を1つ以上入れてください。",
      "Stay within 11 units of staff time and give every one of the five stages at least one measure that would have worked in this incident.",
    ),
    parts: [
      {
        id: "plan",
        type: "plan",
        budget: 11,
        goals: [
          { id: "entry", label: t("入口", "Way in") },
          { id: "signing", label: t("署名", "Signing") },
          { id: "permission", label: t("許可", "Permission") },
          { id: "movement", label: t("移動中", "In transit") },
          { id: "exit", label: t("出口", "Way out") },
        ],
        options: [
          control(
            "second-approver",
            2,
            [],
            t(
              "出金システムの画面で、もう1人が承認する",
              "Add a second approver in the withdrawal system",
            ),
            t(
              "出金の申請ごとに、別の担当者が画面で確かめてから進める。",
              "For each withdrawal request, another person checks it on screen before it goes ahead.",
            ),
          ),
          control(
            "sandbox",
            2,
            ["entry"],
            t(
              "外から来たコードは、社内とつながらない使い捨ての環境だけで動かす",
              "Run outside code only in a throwaway environment cut off from the company",
            ),
            t(
              "選考の課題や調査用のファイルが対象。会社の PC での実行は禁止し、検知もする。",
              "Covers hiring assignments and files under investigation. Running them on company PCs is banned and detected.",
            ),
          ),
          control(
            "faster-pause",
            2,
            [],
            t(
              "出金停止までの時間を、20分から5分に縮める",
              "Cut the time to pause withdrawals from 20 minutes to 5",
            ),
            t(
              "異常の知らせから、出金画面と出金処理を止めるまでの手順を自動化する。",
              "Automate the steps from the alert to stopping the withdrawal page and processing.",
            ),
          ),
          control(
            "signer-check",
            3,
            ["signing"],
            t(
              "署名サービスが、出金 ID・宛先・上限額を自分で照合する",
              "Have the signing service itself check the withdrawal ID, destination and limit",
            ),
            t(
              "頼んできたプログラムを信用せず、出金の記録とそろわない依頼には署名しない。",
              "It does not trust the program that asks. If a request does not match a withdrawal record, it refuses to sign.",
            ),
          ),
          control(
            "block-outbound",
            6,
            ["entry"],
            t(
              "開発者の PC から外への通信を、すべて止める",
              "Block all outside traffic from developer PCs",
            ),
            t(
              "必要な通信先は、1件ずつ申請して開ける。",
              "Destinations are opened one by one on request.",
            ),
          ),
          control(
            "allowance-watch",
            2,
            ["permission"],
            t(
              "ホットウォレットが出した許可と委任を監視し、登録のない相手はすぐ取り消す",
              "Watch the permissions and delegations a hot wallet has given, and revoke unknown ones at once",
            ),
            t(
              "許可を 0 に戻す取引を、あらかじめ用意して練習しておく。",
              "The transaction that sets a permission back to 0 is prepared and rehearsed in advance.",
            ),
          ),
          control(
            "direct-screening",
            1,
            [],
            t(
              "入金の1つ前のアドレスだけを、公開リストと照合する",
              "Check only the address one step before a deposit against public lists",
            ),
            t(
              "リストにあれば保留し、なければすぐ反映する。",
              "Hold the deposit if the address is listed. Otherwise credit it right away.",
            ),
          ),
          control(
            "freeze-desk",
            2,
            ["movement"],
            t(
              "発行体とブリッジの24時間窓口と、凍結依頼のひな形を用意する",
              "Prepare 24-hour contacts at issuers and bridges, with a template for freeze requests",
            ),
            t(
              "TX の一覧・根拠・被害届の番号を、数分でそろえて送れるようにする。",
              "The list of transactions, the reasoning and the police report number can be sent within minutes.",
            ),
          ),
          control(
            "password-rotation",
            1,
            [],
            t(
              "全社員のパスワードを、90日ごとに変える",
              "Make every employee change passwords every 90 days",
            ),
            t(
              "期限が来たら、変えるまでログインできないようにする。",
              "When the time is up, nobody can log in until the password is changed.",
            ),
          ),
          control(
            "hop-tracing",
            2,
            ["exit"],
            t(
              "取引所どうしで盗難アドレスを共有し、入金は何段も前まで、ブリッジも越えてたどる",
              "Share stolen-fund addresses among exchanges and trace deposits back many hops, across bridges too",
            ),
            t(
              "つながりが見つかれば、換金の前に保留し、相手の取引所へ知らせる。",
              "If a link is found, hold the deposit before it is cashed out and tell the other exchange.",
            ),
          ),
        ],
      },
    ],
    hints: [
      t(
        "対策を1つずつ、事件の中に置いてみます。「それがあったら、どの記録の行が変わったか」を答えられない対策は、この事件では効いていません。",
        "Place each measure inside the incident. If you cannot say which row in the logs would have changed, that measure would not have worked here.",
      ),
      t(
        "例：「パスワードを変える」で変わる行を探します。盗まれたのは deploy-bot のトークンで、パスワードは使われていません。だから、変わる行はありません。",
        "Example: look for a row that “change passwords” would alter. What was stolen was the deploy-bot token, and no password was used. So no row changes.",
      ),
      t(
        "sign-helper の依頼は、出金システムも、その画面も通っていません。X1 は、出金を止めたあとも動けました。G0 は T+01:33 にできたばかりで、どのリストにもありません。この3つに引っかかる対策を外し、残りで5つの段階を埋めます。",
        "The requests from sign-helper never touched the withdrawal system or its screens. X1 kept working after the pause. G0 was brand new at T+01:33 and on no list. Drop the measures that fail on these three facts, then cover the five stages with what is left.",
      ),
    ],
    mistakes: [
      {
        when: "second-approver",
        say: t(
          "sign-helper の依頼は、出金システムの画面に表示されたでしょうか。署名の記録を思い出してください。",
          "Did the requests from sign-helper ever appear on the withdrawal system’s screen? Think back to the signing log.",
        ),
      },
      {
        when: "faster-pause",
        say: t(
          "出金を止めても、止まらなかったものがありました。2つ目のチェックポイントを見直してください。",
          "Something kept going even after the pause. Look back at the second checkpoint.",
        ),
      },
      {
        when: "direct-screening",
        say: t(
          "Q2 へ送った1つ前のアドレスは、いつ作られたものでしたか。",
          "When was the address one step before Q2 created?",
        ),
      },
      {
        when: "password-rotation",
        say: t(
          "この事件で使われた合言葉は、社員のパスワードでしたか。",
          "Was the secret used in this incident an employee’s password?",
        ),
      },
    ],
  },
  why: {
    prompt: t(
      "同じ対策が、いつも正解とは限りません。過去の事例を読み、それぞれの事件で最初に効いたはずの考え方を選んでください。使わない候補もあります。",
      "The same measure is not always the right one. Read the past cases and choose the idea that would have helped first in each. Some options are not used.",
    ),
    parts: [
      {
        id: "lessons",
        type: "match",
        options: [
          {
            id: "read-backup",
            label: t(
              "利用者に、復元用の言葉を紙で保管してもらう",
              "Ask users to keep their recovery words on paper",
            ),
          },
          {
            id: "independent-screen",
            label: t(
              "画面とは別の機器で、宛先と中身を読んでから署名する",
              "Read the destination and content on a separate device before signing",
            ),
          },
          {
            id: "spread-keys",
            label: t(
              "必要な数の鍵が一度に奪われないよう、管理する組織を分ける",
              "Spread keys across organizations so that enough of them cannot be taken at once",
            ),
          },
          {
            id: "more-blocks",
            label: t(
              "取引が確定するまで待つ時間を長くする",
              "Wait longer before treating a transaction as final",
            ),
          },
          {
            id: "match-record",
            label: t(
              "署名する側が、出金の記録と照合してから署名する",
              "Have the signer compare each request with the withdrawal record before signing",
            ),
          },
          {
            id: "whole-pattern",
            label: t(
              "1件ずつは正しく見えても、多くの口座にまたがる動きを合わせて見て止める",
              "Look at activity across many accounts together and stop it, even if each request seems valid",
            ),
          },
          {
            id: "contract-audit",
            label: t(
              "コントラクトの計算の誤りを、公開前の検査で見つける",
              "Find arithmetic mistakes in a contract with a review before release",
            ),
          },
        ],
        items: [
          {
            id: "binance-2019",
            label: t("Binance（2019年5月）", "Binance (May 2019)"),
            answer: "whole-pattern",
          },
          {
            id: "ronin-2022",
            label: t("Ronin ブリッジ（2022年3月）", "Ronin bridge (March 2022)"),
            answer: "spread-keys",
          },
          {
            id: "bybit-2025",
            label: t("Bybit（2025年2月）", "Bybit (February 2025)"),
            answer: "independent-screen",
          },
          {
            id: "binance-2026",
            label: t("Binance（2026年10月）", "Binance (October 2026)"),
            answer: "match-record",
          },
        ],
      },
    ],
    hints: [
      t(
        "事例ごとに「攻撃者が手に入れたもの」を1語で書き出します。利用者の合言葉、鍵、画面、署名サービス。そこから、足りなかった確認を考えます。",
        "For each case, write down in one word what the attacker got hold of: users’ secrets, keys, the screen, or the signing service. Then think about which check was missing.",
      ),
      t(
        "Bybit では、担当者は中身を確かめたつもりでした。確かめた「画面」が偽物だったからです。2026年の Binance では、出金の手続きそのものを通っていません。",
        "At Bybit, the staff believed they had checked the content, but the screen they checked was lying. At Binance in 2026, the requests never went through the withdrawal process at all.",
      ),
    ],
    mistakes: [],
  },
  explanation: {
    body: [
      t(
        "選んだ5つは、どれも「この行が変わった」と言える対策です。署名の照合があれば、最初の2件で止まりました。許可の監視があれば、K-006 の 3,500,000 KUSD は出ていません。凍結の窓口が T+01:10 に動いていれば、5,105,000 KUSD を止める機会がありました。",
        "With each of the five you chose, you can point to a row that would have changed. A check by the signer would have stopped the first two requests. Watching permissions would have kept the 3,500,000 KUSD of K-006. A freeze desk acting at T+01:10 would have had a chance at 5,105,000 KUSD.",
      ),
      t(
        "停止を速くすることも、2人で承認することも、無駄ではありません。ただ、この事件では攻撃者がその外側を通りました。対策は、攻撃の道すじに重ねてから選びます。",
        "A faster pause and a second approver are not useless. In this incident, though, the attacker went around both. Lay a measure over the path of the attack before you choose it.",
      ),
      t(
        "どれか1つに頼らないことも大切です。入口で見逃しても署名で止め、署名で見逃しても出口で止める。段階ごとに、別の人と別の仕組みを置きます。",
        "Nor should you rely on any single one. If the way in is missed, signing stops it. If signing misses it, the way out does. Put different people and different mechanisms at each stage.",
      ),
    ],
    real: t(
      "Elliptic は、出口になる取引所からは、元の盗難アドレスが何段も先にしか見えず、割合だけで判定すると、分けて混ぜた資金を見落とすことがあると注意しています。FATF は、送金する人と受け取る人の情報を事業者どうしで伝える決まり（トラベルルール）を示しており、疑わしい取引の発見や凍結を助けます。",
      "Elliptic warns that an exchange at the way out may see the original theft address only after many hops, and that a percentage threshold can miss funds that were split and mixed. FATF guidance sets out the Travel Rule, under which providers pass on sender and recipient information. It helps with spotting suspicious transfers and freezing them.",
    ),
    sources: [SOURCES.ellipticCompliance, SOURCES.fatf, SOURCES.fbiInterview],
  },
};

export const EPISODE = {
  id: "s1e01",
  number: 1,
  title: t("最初の3時間", "The first three hours"),
  summary: t(
    "深夜の取引所で、見覚えのない送金が続きます。行き先を追い、止まらなかった理由と侵入の入口を突き止め、次に止める場所を決めます。",
    "In the middle of the night, an exchange sees transfers nobody recognizes. Trace where they went, find out why they would not stop and how the intruder got in, then decide where to stop it next time.",
  ),
  briefing: [
    t(
      "あなたは、架空の暗号資産取引所「ナギサ取引所」の追跡デスクに入ったばかりです。深夜、出金用のウォレットから、だれも申請していない送金が続けて出ました。",
      "You have just joined the tracing desk at Nagisa Exchange, a fictional crypto exchange. In the middle of the night, its withdrawal wallet made a series of transfers that nobody had requested.",
    ),
    t(
      "事故の始まりを T+00:00 とします。T+00:20 は20分後、T−05:10 は5時間10分前です。出金は T+00:20 に止めました。それでも、一部の資金はまだ動いています。",
      "The start of the incident is T+00:00. T+00:20 means 20 minutes later, and T−05:10 means 5 hours 10 minutes earlier. Withdrawals were paused at T+00:20, yet some of the money is still moving.",
    ),
    t(
      "6つのチェックポイントを順に進みます。それぞれ「特定する」「なぜそう判断したかを示す」の2段階で、両方が通ると解説が開き、次へ進めます。",
      "There are six checkpoints, in order. Each has two steps: identify it, then show why you concluded that. Pass both to open the explanation and move on.",
    ),
  ],
  checkpoints: [
    peelCheckpoint,
    allowanceCheckpoint,
    clusterCheckpoint,
    bridgeCheckpoint,
    intrusionCheckpoint,
    defenseCheckpoint,
  ],
  ending: [
    t(
      "朝の会議で、あなたの記録が読み上げられました。K16 と W4 は監視と凍結の依頼へ、Q2 はミナト取引所への照会へ、nagisa-status.example は各社への共有へ回ります。",
      "Your notes were read out at the morning meeting. K16 and W4 go to monitoring and a freeze request, Q2 goes to Minato Exchange as an inquiry, and nagisa-status.example is shared with other companies.",
    ),
    t(
      "まだ追えていない道もあります。交換プール W3 へ入った 900,000 KUSD と、K9 へ支払われた 90 BTC です。",
      "Some paths are still open: the 900,000 KUSD that entered the swap pool W3, and the 90 BTC paid to K9.",
    ),
  ],
};
