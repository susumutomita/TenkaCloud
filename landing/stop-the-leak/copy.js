// The Japanese strings are also the static text of index.html; a test keeps the two equal.
export const COPY = {
  ja: {
    pageTitle: "情報漏洩を止める1問 | TenkaCloud",
    games: "ゲーム一覧へ",
    title: "他人の情報が見えてしまう。止めてください。",
    lead: "ここは架空の会員サイトです。あなたは「会員A」としてログインしています。見えてはいけない情報まで見えてしまうので、サイトの設定を直してください。",
    where:
      "住所や連絡先はすべて架空です。サーバーの役は、このブラウザーのタブの中で動くプログラムが務めます。",
    restart: "最初からやり直す",
    step1: "見比べる",
    step1Body:
      "サーバーは、会員の情報を預かっているコンピューターです。番号を付けて頼むと、その番号の情報を返します。まず自分の情報を開き、次に番号だけを会員Bのものに変えてください。",
    readSelf: "自分（会員A）の情報を開く",
    readOther: "番号を変えて、会員Bの情報を開く",
    step1Done:
      "ログインしているのは会員Aだけなのに、番号を変えると会員Bの住所と連絡先まで見えました。これが情報漏洩です。次はルールを直します。",
    step2: "ルールを直す",
    step2Locked: "自分と会員Bの両方の情報を開くと、ここに進めます。",
    step2Body:
      "サーバーは、情報を返す前に次のルールを確かめています。会員Bの情報は会員Aに見せず、自分の情報はこれまでどおり見られるルールを選んでください。",
    ruleLegend: "情報を返してよい相手",
    current: "いまのルール",
    rules: {
      all: "ログインしていれば、だれの情報でも返す",
      deny: "だれの情報も返さない",
      observed: "いまある2件の番号だけ返す",
      owner: "頼んだ人が、その情報の持ち主のときだけ返す",
      throttle: "開ける回数をきびしく制限する",
      off: "サイトを止める",
    },
    hint: "ヒントを見る",
    hintBody:
      "会員の情報には、1件ずつ持ち主がいます。会員が増えても正しく働くのは、番号の一覧ではなく「頼んだ人」と「持ち主」を比べるルールです。",
    apply: "このルールに変える",
    applied: "ルールを変えました。次に頼まれたときから効きます。",
    step3: "確かめる",
    step3Locked: "ルールを変えると、ここに進めます。",
    step3Body:
      "漏洩が止まり、本人は使えるかを8回の閲覧で確かめます。会員AとBの両方の立場で、いまある情報と、その場で新しく作る情報を開きます。",
    verify: "確かめる",
    verifying: "確かめています",
    passed: "漏洩が止まりました。本人はこれまでどおり使えます。",
    failed: "まだ直っていません。",
    leakRemains: "他人の情報がまだ見えます。",
    ownBlocked: "本人が自分の情報を開けません。漏洩だけを止めて、本人には返す必要があります。",
    ownFreshBlocked:
      "新しく登録された情報を本人が開けません。番号を並べたルールは、増えた情報に対応できません。",
    stopped:
      "他人の情報は出ていませんが、相手を確かめて断ったのではなく、サイトごと使えなくなっています。",
    notObserved: "先に、自分と会員Bの情報を開いて見比べてください。",
    retry: "上のルールを選び直すと、何度でも確かめられます。",
    tableCaption: "8回の閲覧の結果",
    who: "だれが、だれの情報を",
    known: "いまある情報",
    fresh: "新しく作った情報",
    pair: { aa: "A → 自分", ab: "A → B", ba: "B → A", bb: "B → 自分" },
    cell: { 200: "返した", 403: "断った", 429: "制限中", 503: "停止中", 404: "なし" },
    cellOk: "よい",
    cellBad: "だめ",
    learnTitle: "この1問で起きていたこと",
    learn:
      "ログインは「だれか」を確かめるだけです（認証）。「その人に見せてよいか」は、情報を返すたびに別に確かめます（認可）。このサイトには、その2つ目の確認がありませんでした。",
    limits:
      "止まったのは、これからの閲覧です。すでに見られた情報は取り戻せません。また、この1問の合格は、ほかのサイトの安全を保証しません。",
    workTitle: "仕事のコードでは、どこを見る？",
    work1: "選んだルールは、サーバーの中で次の設定になっています。",
    work2:
      "サーバーは、情報を返す直前に「頼んだ人」と「持ち主」を比べます。画面でボタンを隠しても、番号を直接頼まれれば返してしまうので、必ずサーバーで確かめます。",
    work3:
      "テストは2種類を対で書きます。本人が開けること、他人が断られること。断るテストだけでは、全員を止めてしまった失敗に気づけません。",
    nextTitle: "次にできること",
    nextLong: "同じ題材の長い演習を見る（主催者が Docker で開くもの）",
    nextHost: "自分のPCでチームの演習を開く",
    nextCompare: "ブラウザー・Simulator・実 AWS の違いを見る",
    answerTitle: "サーバーの返事",
    answerEmpty: "ボタンを押すと、サーバーから返ってきた内容がここに出ます。",
    asked: "会員Aとして頼んだ内容",
    recordOf: { a: "会員Aの情報", b: "会員Bの情報" },
    fields: { name: "名前", address: "住所", contact: "連絡先" },
    status: {
      200: "200：情報を返した",
      403: "403：見せてよい相手ではないので断った",
      429: "429：回数の制限で返さなかった",
      503: "503：サイトが止まっていて返せなかった",
    },
    seen: {
      self200: "自分の情報です。見えて問題ありません。",
      other200: "会員Bの情報です。会員Aのあなたに見えてはいけません。",
      selfNo: "自分の情報が開けません。本人が使えなくなっています。",
      other403: "会員Bの情報は断られました。",
      otherNo: "会員Bの情報は出ませんでしたが、サイトごと使えなくなっています。",
    },
    raw: "返事をそのまま見る",
    lostTitle: "確認できていません。",
    lostBody:
      "サーバー役のプログラムが止まったか、返事がありませんでした。合格でも不合格でもありません。新しく始めてください。",
    restarted: "新しいサーバーで始めました。前の記録は残っていません。",
    footer:
      "このページに入力欄はありません。操作や結果は外部へ送りません。再読み込みするかタブを閉じると、サーバー役と記録は消えます。",
  },
  en: {
    pageTitle: "Stop the leak: one exercise | TenkaCloud",
    games: "All games",
    title: "Someone else’s data is showing. Make it stop.",
    lead: "This is a fictional membership site, and you are signed in as “Member A”. It shows you information you should not see. Fix the site’s setting.",
    where:
      "Every address and contact is fictional. The server’s part is played by a program running inside this browser tab.",
    restart: "Start over",
    step1: "Compare",
    step1Body:
      "A server is a computer that keeps the members’ information. Ask with a number and it returns the record with that number. Open your own record first, then change only the number to Member B’s.",
    readSelf: "Open my own record (Member A)",
    readOther: "Change the number, open Member B’s",
    step1Done:
      "Only Member A is signed in, yet changing the number showed Member B’s address and contact. That is a data leak. Next, fix the rule.",
    step2: "Fix the rule",
    step2Locked: "Open both your own and Member B’s record to continue here.",
    step2Body:
      "The server checks this rule before it returns a record. Choose a rule that keeps Member B’s record from Member A, while each member can still see their own.",
    ruleLegend: "Who may receive a record",
    current: "Current rule",
    rules: {
      all: "Return anyone’s record to any signed-in member",
      deny: "Return no records to anyone",
      observed: "Return only the two numbers that exist now",
      owner: "Return a record only when the person asking owns it",
      throttle: "Strictly limit how often records can be opened",
      off: "Shut the site down",
    },
    hint: "Show a hint",
    hintBody:
      "Every record has an owner. To keep working as members join, a rule should compare the person asking with the owner, not list numbers.",
    apply: "Use this rule",
    applied: "The rule is changed. It applies from the next request.",
    step3: "Check",
    step3Locked: "Change the rule to continue here.",
    step3Body:
      "Eight reads check that the leak has stopped and owners can still use the site. They act as both Member A and Member B, on the existing records and on new ones created on the spot.",
    verify: "Check it",
    verifying: "Checking",
    passed: "The leak has stopped, and owners can use the site as before.",
    failed: "It is not fixed yet.",
    leakRemains: "Someone else’s record is still visible.",
    ownBlocked:
      "Members cannot open their own record. Stop only the leak, and keep returning records to their owners.",
    ownFreshBlocked:
      "Members cannot open their own newly added record. A rule that lists numbers cannot keep up with new ones.",
    stopped:
      "Nobody else’s record is shown, but the site did not check who was asking. It is simply unusable for everyone.",
    notObserved: "First open your own record and Member B’s, and compare them.",
    retry: "Choose another rule above and check again as often as you like.",
    tableCaption: "Results of the eight reads",
    who: "Who opened whose",
    known: "Existing record",
    fresh: "New record",
    pair: { aa: "A → own", ab: "A → B", ba: "B → A", bb: "B → own" },
    cell: { 200: "returned", 403: "refused", 429: "limited", 503: "shut down", 404: "none" },
    cellOk: "good",
    cellBad: "bad",
    learnTitle: "What was wrong here",
    learn:
      "Signing in only proves who you are (authentication). Whether you may see a record is a separate check, needed every time a record is returned (authorization). This site was missing that second check.",
    limits:
      "This stops future reads only. Information that was already seen cannot be taken back. Passing this one exercise does not guarantee that any other site is safe.",
    workTitle: "Where is this in real code?",
    work1: "Inside the server, the rule you chose became this setting.",
    work2:
      "The server compares the person asking with the owner just before it returns a record. Hiding a button on the page is not enough, because the number can still be requested directly.",
    work3:
      "Write tests in pairs: the owner can open the record, and someone else is refused. With only the refusal test, you would miss a mistake that locks everyone out.",
    nextTitle: "What you can do next",
    nextLong: "See the full-length exercise on this topic (an organizer runs it with Docker)",
    nextHost: "Host a team exercise on your own PC",
    nextCompare: "Compare the browser, the Simulator and real AWS",
    answerTitle: "The server’s answer",
    answerEmpty: "Press a button and what the server returned appears here.",
    asked: "Asked as Member A",
    recordOf: { a: "Member A’s record", b: "Member B’s record" },
    fields: { name: "Name", address: "Address", contact: "Contact" },
    status: {
      200: "200: returned the record",
      403: "403: refused, this person may not see it",
      429: "429: not returned because of the limit",
      503: "503: not returned because the site is shut down",
    },
    seen: {
      self200: "This is your own record. Seeing it is fine.",
      other200: "This is Member B’s record. You, Member A, should not see it.",
      selfNo: "Your own record does not open. The owner can no longer use the site.",
      other403: "Member B’s record was refused.",
      otherNo: "Member B’s record did not appear, but the whole site is unusable.",
    },
    raw: "See the raw answer",
    lostTitle: "Nothing has been verified.",
    lostBody:
      "The program playing the server stopped or did not answer. This is neither a pass nor a fail. Please start again.",
    restarted: "Started with a new server. Nothing from before is kept.",
    footer:
      "This page has no input fields, and it does not send your actions or results anywhere. Reloading or closing the tab removes the server and its records.",
  },
};
