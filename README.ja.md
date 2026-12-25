<!-- markdownlint-disable MD033 -->
<div align="center">

[English](./README.md) | **日本語** | [Español](./README.es.md)

# TenkaCloud

**社員のクラウド研修を、実践型に。**<br>
手を動かして、成果は点数で見える。

TenkaCloud は、GameDay 型のチーム戦や CTF 型のフラグ問題のような、ハンズオン形式のクラウド競技会を開くための、セルフホスト可能な Apache-2.0 ライセンスのプラットフォームです。社内研修、勉強会、コミュニティイベントで使えます。開催者は 1 つのコンソールで大会・チーム・問題環境・採点・ヒントを管理し、参加者はチームキーを使ってローカルの演習や AWS の問題に挑戦します。

参加者は[ローカル stdio／クラウド HTTP の MCP](./docs/mcp.md)を通じて、手元の AI エージェントから問題の探索、準備済み Docker 演習の開始、提出・採点、進捗確認も行えます。

<table>
<tr>
<td width="50%" align="center" valign="top">

**A. ローカルで試す** <sub>(AWS アカウント不要)</sub>

[![Open in GitHub Codespaces](https://github.com/codespaces/badge.svg)](https://codespaces.new/susumutomita/TenkaCloud)

</td>
<td width="50%" align="center" valign="top">

**B. AWS で大会を開く** <sub>(AWS アカウント・利用料金あり)</sub>

[**AWS にデプロイする →**](#aws-にデプロイする)

</td>
</tr>
</table>

<a href="./landing/videos/lp/tenkacloud-60s.mp4">
  <img src="./docs/assets/lp-60s/tenkacloud-60s-preview.gif" alt="1 分でわかる TenkaCloud: 参加者ポータルで解いて得点する → PC 1 台で大会を開く → 同じ問題をローカルの Simulator で解く" width="800">
</a>
<br>
<sub>1 分でわかる TenkaCloud (61 秒・音楽あり・ナレーションなし)。画面はすべてローカルで起動して撮影した実物です。Simulator の場面で動かしているのは Hello World です。<a href="./docs/assets/lp-60s/README.md">収録条件</a>。現在の起動手順は以下を参照してください。以前の 30 秒版 (音声なし): <a href="./landing/videos/lp/tenkacloud-30s.mp4">16:9 MP4</a> · <a href="./landing/videos/lp/tenkacloud-30s-vertical.mp4">9:16 MP4</a></sub>

**[▶ 情報漏洩を止める1問を、ブラウザーで試す](https://tenkacloud.com/stop-the-leak/?lang=ja)** <sub>(登録・インストール・AWS アカウント不要。データは架空です)</sub>

[ランディングページ](https://tenkacloud.com) · [役割別マニュアル](https://tenkacloud.com/docs/manual/) · [デモポータル](https://tenkacloud.com/portal-demo/?demo=1) · [クイックスタート](#クイックスタート) · [自分の問題を追加する](#自分の問題を追加する)

[![CI](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml/badge.svg)](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/susumutomita/TenkaCloud/graph/badge.svg?token=WfleGvJor9)](https://codecov.io/gh/susumutomita/TenkaCloud)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](./LICENSE)

<a href="https://www.producthunt.com/products/tenkacloud?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-tenkacloud" target="_blank" rel="noopener noreferrer"><img alt="TenkaCloud - Open-source cloud competitions on real AWS accounts | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1209524&amp;theme=light&amp;t=1785406694086"></a>

</div>

> TenkaCloud は独立したオープンソースプロジェクトであり、Amazon Web Services, Inc. と提携・承認・後援を受けたものではありません。AWS および関連する商標は Amazon.com, Inc. またはその関連会社の商標です。

英語版が正本であり、この日本語版は追従して更新されます。内容に差異がある場合は [README.md](./README.md) を優先してください。

---

## 概要

- **何か:** 自分たちのハンズオン型クラウド研修や競技会を開くための OSS。PC 1 台の勉強会から AWS 上で開く大会まで対応する。
- **誰向けか:** 社内のクラウド研修、勉強会、コミュニティイベントの開催者。参加者は開催者から受け取るポータル URL とチームキーだけで参加できる。
- **どこで動くか:** PC 1 台のローカル（SQLite、コンテナ演習には Docker、AWS アカウント不要）、または AWS（Lambda、Cognito、Turso または DynamoDB）。基盤そのものを置ける場所はローカルと AWS だけである。
- **演習が使うクラウド:** AWS（CloudFormation）。チームごとに競技者アカウントを分ける。Google Cloud（Infrastructure Manager）・Azure（Bicep）・さくらのクラウド（AppRun）と、複数クラウドにまたがる問題は開発中で、大会での動作は確認できていない。[runtime の実行状況](./apps/developer-portal/src/app/developers/docs/reference/runtime-matrix/page.ja.mdx)を参照。
- **採点方法:** フラグ、複数フラグ、定期チェック。組み込みの Cryptography Battle のようなリアルタイムのバトルもある。
- **問題の入手先:** [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge) のカタログ、または自分の非公開 Problem Pack。
- **連携:** AI エージェント向けの [MCP サーバー](./docs/mcp.md)と、CTFd の問題から TenkaCloud の Docker 演習を起動する [CTFd プラグイン](./integrations/ctfd/README.md)。

## クイックスタート

大会へ招待された方は、**開催者から受け取った参加者ポータルの URL とチームキー**を使ってください。自分でインストールやデプロイをする必要はありません。

### ローカルで試す (AWS 不要)

macOS、Linux または WSL2 に Git、Make、**Bun 1.4.4**、[Rust](https://rustup.rs)（C コンパイラを含む）を用意します。Docker 問題には Docker Engine と Compose v2 が必要です。組み込みの Cryptography Battle は Docker も AWS も使いません。開発ツールのバージョンは [mise.toml](./mise.toml) にあります。

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make install
make local
```

Claude Code があれば、clone したリポジトリで `claude` を起動し、`/tenkacloud-setup` と入力します。Claude Code が環境とポートを確かめ、開催の目的を聞いて `make install` を実行します。最後に、自分の端末で実行する `make local` のコマンドを組み立てます。

最初の `make local` はホストをコンパイルするので、数分かかります。その後 `make tenkacloud` を実行すると、画面と問題を含む同じホストを、1 つの実行ファイル `rust/target/release/tenkacloud` として作ります。Linux でのビルドには `musl-gcc` も要ります（Debian と Ubuntu では `sudo apt install musl-tools`）。できたファイルは、ディストリビューションを選ばずに起動します。OS と CPU が同じ別の PC へコピーして `./tenkacloud` を実行すれば、大会を開けます。その PC に Git・Bun・Node・Rust は要りません。Docker は Docker 問題を使うときだけ必要です。データは `~/.local/share/tenkacloud`（macOS では `~/Library/Application Support/TenkaCloud`）に保存します。ここでの `make down`・`make local-reset`・`make local-clear` に当たる操作は、`tenkacloud down`・`tenkacloud reset`・`tenkacloud clear` です。すべての指定は `tenkacloud help` で確認できます。

1. 表示された開催者 URL を開き、対話ターミナルで `make local` を起動するたびに一度だけ表示される新しい**主催者キー**でログインする。ユーザー名やパスワードは不要である。
2. 大会・チーム・問題を選び、問題環境を準備して大会を開始する。
3. 各チームへ参加者 URL とそのチームのキーを配る。Docker 問題は参加者が必要なときに **Start / resume** で起動する。
4. 問題を解いて指定された解答を送信し、得点を確認する。

**自分のアプリを問題にするには:** `make local LOCAL_ARGS="--application /absolute/path/to/application"` で、このマシンのアプリをそのアプリ自身のコマンド（Makefile の `local` ターゲット、または `package.json` の `local` スクリプト）で起動し、大会につなぎます。TenkaCloud はアプリの CDK の出力を読み取り、すべてのスタックの進捗を数の上限なしに表示し、アプリの模擬 AWS アカウントを使って答えを判定します。アプリのファイルは変更しません。最初の起動でデータディレクトリに問題の下書きを作るので、問題文・配点・判定方法を書いてください。アプリは自分の権限で動くため、信頼できるものだけを取り込んでください。同じマシンでの開催だけで使えます。詳しくは[問題作成者マニュアル](apps/developer-portal/src/app/developers/docs/manual/problem-author/page.ja.mdx)を参照してください。

**起動中に主催者キーを再発行するには:** 別の対話ターミナルで、同じデータディレクトリを指定して `make local-reset` を実行します。対話ターミナルで `make local` を起動するたびにも新しいキーを発行します。どちらも古い主催者キーとログインを失効させますが、大会・得点・参加者キー・問題のデータを保持します。非対話起動と public/container 起動では既存のキーを保持し、ログにキーを出力しません。`make local-clear` は主催者キーを保持し、大会履歴を削除します。

**競技データを消すには:** `make local-clear` は確認後に大会履歴と所有する Docker 問題データを削除します。主催者アクセスと host 設定は保持します。host を停止してから実行してください。停止や主催者キー再発行とは別操作です。

**いったん停止するには:** 別のターミナルで `make down` を実行します。このコントローラーと所有する Docker 環境を停止し、DB・キー・コンテナーの書き込み領域・ボリュームを保持します。次の `make local` の後、オンデマンドの問題は参加者がポータルから再開します。プロセスのメモリーは保持せず、大会の時計もリセットしません。問題環境を削除するときは、大会の **Teardown** を使います。

[開催者マニュアル](./apps/developer-portal/src/app/developers/docs/manual/organizer/page.ja.mdx)

### Tailscale 経由で別の端末から参加する

まず同じ PC で起動・参加・得点を確認します。別端末からは、接続済みの開催端末自身の Tailscale IPv4 を指定して起動します。初参加者のアプリ導入・アカウントの照合・専用端末共有・権限確認は [初回接続の手順](https://tenkacloud.com/docs/getting-started/#tailscale-first-connection) に従います。会社の tailnet や端末を承認なしに共有しないでください。

開催端末と参加者の端末は Tailscale 1.104.4 以降にします。`tailscale version --daemon` で表示された版と手元の `tailscaled` を確認します。文書どおりの参加は TCP 5175 の HTTP で、Tailscale SSH と Tailscale Serve は使いません。大会の前に、開催端末の `tailscaled` へ `TS_SSH_DISABLE_FORWARDING=1` を設定して再起動し、参加者が TCP 5175 以外へ到達できる allow-all を置き換えます。Docker 演習を使うときだけ、設定済み gateway の範囲も許可します。手順、許可の例、headscale を開催に使わない理由は [セキュリティ注記](https://tenkacloud.com/docs/getting-started/#tailscale-client-security) にあります。

```bash
make local LOCAL_ARGS="--lan $(tailscale ip -4) --unsafe-lan"
```

対話できる実ターミナルで実行し、出力をログへリダイレクトして主催者キーを取得しようとしないでください。開催者はこの PC の `http://127.0.0.1:5174/` を使い、参加者には表示された `http://<開催端末IPv4>:5175/` と自分のチームのキーだけを渡します。チーム画面の招待リンクをコピーする場合は `<参加者URL>/login#invite=<チームキー>` の形式です。リンク自体が秘密なので、本人にだけ渡し、公開ログや画像に含めません。5174 は参加者へ forward / proxy しません。

`--lan` は HTTP の待受指定で、VPN や firewall を設定しません。参加者向けは TCP 5175、Docker を使う場合だけ設定済み gateway（デフォルト TCP 5200–5239）の許可を確認します。gateway は使用中の port だけ listen します。まず Docker を使わない native 問題（例: Crypto Battle）でログイン・操作・得点を確認してください。別端末から Docker 問題を使うには対応 native Linux の明示的な隔離モードが必要で、Mac / Docker Desktop は未対応です。隔離なしの開始・再開・復旧は拒否します。全員を信頼できる仲間内に限り、`--unsafe-docker-lan` を足すと（`make local LOCAL_ARGS="--lan $(tailscale ip -4) --unsafe-lan --unsafe-docker-lan"`）、チーム間のネットワーク隔離なしで Docker 問題を出せます。ほかのチームの演習・host・LAN に到達できます。`--competition-network`、`--vpn-peers`、公開 origin とは組み合わせられず、分離ありで準備した大会は拒否されるため、新しい大会を作ってください。Docker 自体が利用不可なら、起動時と主催者画面に理由を示し、Docker 問題は新しい大会で選べません。Docker を利用可能にした後の再起動は主催者と保守時間を調整してください。

この IP 起動では MagicDNS 名の URL を使わず、表示された IP の URL と照合します。Tailscale のアカウント切替などで IP が変わっても、稼働 host の待受は自動で変わりません。停止・再開を調整して正しい IP で起動し直します。接続成功は、参加者 PC 全体や家庭 LAN の隔離、全問題の競技開催の実証ではありません。

### Codespaces で開発環境を開く

<div align="center">
  <a href="./docs/assets/codespaces-local-mode/codespaces-local-mode-readme-1280x720.mp4">
    <img src="./docs/assets/codespaces-local-mode/codespaces-local-mode-readme-preview.gif" alt="GitHub Codespaces のローカルモードを日英 2 言語で 15 秒で紹介する動画" width="800">
  </a>
  <br>
  <sub>日英 2 言語で 15 秒の Codespaces 紹介。現在は以下の手順で開催者コンソールと参加者ポータルを起動します。</sub>
</div>

[![Open in GitHub Codespaces](https://github.com/codespaces/badge.svg)](https://codespaces.new/susumutomita/TenkaCloud)

新しい Codespaces は [.devcontainer/post-create.sh](./.devcontainer/post-create.sh) で、`mise.toml` の指定版 Bun を[公式 installer](https://bun.com/docs/installation)から導入し、版を確認してから `make install` を実行します。依存の lifecycle script は無効にし、Husky だけ明示的に準備します。指定した universal image の `/home/codespace/.bun` を使い、新しいターミナルには `remoteEnv` で PATH を設定します。問題は `make local` が指定の sources から取得し、Git submodule は使いません。

既存の Codespace は checkout を更新しただけでは初期化を再実行しません。この revision の採用後、依存を準備する場合はリポジトリのルートで次を明示的に実行します。host が稼働中なら先に保守時間を調整してください。Codespace の再構築や host の起動は行わないコマンドです。

```bash
bash .devcontainer/post-create.sh
export PATH="${BUN_INSTALL:-$HOME/.bun}/bin:$PATH"
bun --version # mise.toml の指定版を確認
```

設定した port は従来どおり 5174 と 5175 です。Codespaces 内の `make local` は端末名・転送ドメインを検証し、各 port の完全一致 HTTPS origin を選びます。明示した public origin は優先します。native public mode を使うため両 listener はコンテナーのインタフェースに待ち受け、Docker/Compose 問題は除外し、起動ログにはキーを出しません。主催者 port 5174 は Private のままにし、キーが必要なら同じデータディレクトリを指定した `make local-reset` を非共有の対話ターミナルで実行します（古い主催者セッションを失効させます）。port の公開設定と proxy の信頼は自動変更しません。[Codespaces 手順](https://tenkacloud.com/docs/getting-started/#codespaces-native)も参照してください。origin・認証のローカル回帰は確認しましたが、実 Codespaces の proxy・browser・リモート競技は未検証です。動画は以前の構成の紹介です。

### AWS にデプロイする

クラウド開催は Lambda・Cognito と選択した Turso / DynamoDB で、汎用 CloudFormation 配置、flag / multi-flag・定期採点、参加者の Console / CLI アクセス、Cryptography Battle などの組み込み coordination を実行します。Docker / Compose 問題はローカルで実行します。この checkout は**統合検証中の候補版**です。実 AWS での大会全体のリハーサルと、Battle の一斉アクセス性能には検証が残っています。環境ファイルの `CDK_PARAM_CONTROL_DATA_BACKEND` で `turso` または `dynamodb` を選択します。Turso には DB URL と既存の SSM トークンパラメーターが必要です。[DB 設定](./infrastructure/README.md#database-selection)を参照してください。

新規環境の stack 名は `tenkacloud-cloud` 系とし、既存の `tenkacloud-lite` 系 stack は名前を維持します。CLI が Lite / cloud の既存環境を検出します。両方ある場合は `TENKACLOUD_STACK_LAYOUT=lite` または `cloud` を明示します。公開 cloud-v1 の DB・resource 構成は自動移行しません。両 DB とも 99 チーム、SQL coordination は 4 MiB 上限です。現行の 8 template はすべて `TemplateBody` の 51,200 bytes 以内です。実 AWS での配置確認は別途必要です。[既存環境のstack名と制限](./infrastructure/README.md#existing-installations-and-resource-identity)を確認してください。

AWS CLI のプロファイル、アカウント、リージョン、開催者のメールアドレスを用意します。`make env-init` で公開設定を入力すると、選択した `infrastructure/environments/<ENV>/.env` を所有者だけが読める権限で作成します。既存ファイルは保持するため、設定を変更する場合は編集してください。

```bash
aws sts get-caller-identity
make env-init ENV=development
make deploy ENV=development
```

Turso を使う場合は、`env-init` の後に `make turso-live ENV=development` を実行します。対話ウィザードで CLI・ログイン・DB・SSM トークンを設定し、配置前に確認します。`make turso-live-guide` は手順を表示し、`make turso-token-rotate ENV=development` はトークンを表示せずに再発行します。[初回設定とローテーション](./infrastructure/README.md#first-run-setup-and-turso-credential-rotation)を参照してください。

`make deploy` は標準の `CDKToolkit` を検証して再利用し、存在しない場合だけ固定版の公式 CDK bootstrap で作成します。続けて `--require-approval never` で配置します。新規環境と復旧済み環境では CI でも追加のフラグや承認入力は不要です。catalog pin のない旧 Lite の初回更新は、大会が進行中でないことの明示確認が必要です。コマンドは配置先・権限・費用の注意事項を表示します。[bootstrap と呼び出し元の権限](./infrastructure/BOOTSTRAP-IAM.md)を確認してください。標準の CloudFormation 実行 role はデフォルトで `AdministratorAccess` を使います。アプリケーションの実行 role には付与しません。配置時には CodeBuild 用の非公開 source ZIP を毎回別 key に upload し、正確な S3 version を保存します。source bucket は基盤の destroy 後も残り、別途確認して清掃するまで保存料金が発生します。保存した大会・配置は catalog 更新後も元の snapshot を使います。[catalog の固定と旧データの回復](./infrastructure/README.md#update-the-problem-catalog)を参照してください。

AWS コンソールから配置する場合は、[クラウド pipeline](./infrastructure/README.md#cloud-deployment-pipeline)のソース設定と、CodeBuild role の配置権限を確認します。launcher の作成と build の開始は別の操作です。build の開始権限は、配置先を管理できる担当者に限定してください。

参加者を招く前に、テスト用の大会とチームで問題を開き、解答を送信して得点まで確認します。

**大会が終わったら:** `make destroy ENV=development` でアカウント・リージョン・所有する対象を確認し、基盤とデフォルトの所有データを削除します。問題環境は基盤を削除する前に大会の Teardown 操作で撤収します。DynamoDB テーブルはデフォルトで削除し、明示的に retain を設定した場合だけ保持します。通常の destroy は外部 Turso の行を残します。`make destroy-all` はその行のリセットと、スタックが所有していた保持データの削除を明示的に実行します。残したストレージや AWS リソースには料金が発生する場合があります。現行の処理と復旧手順は[配置と撤収](./infrastructure/README.md#current-checkouts-setup-and-teardown-boundary)を参照してください。

destroy は承認後、CloudFormation の所有情報を検証した S3 バケットのうち、配置済みの削除ポリシーが `Delete` のものだけを空にします。オブジェクトのバージョンと削除マーカーも削除してから、スタックを撤収します。通常の destroy は `Retain` ポリシーのバケットと内容を残します。明示した `destroy-all` は保持対象の内容も空にしますが、`Retain` ポリシーのバケット本体は残ります。呼び出し元には、CloudFormation の実行権限とは別に[直接 S3 を清掃する権限](./infrastructure/BOOTSTRAP-IAM.md#direct-deployment-and-cleanup-permissions)が必要です。

AWS 資源を使う問題には検証済みの競技者アカウントが必要です。自分で行う自己検証では、イベント作成とキー発行の前にリスクを明示的に確認すると、開催用アカウントを選択できます。作成済みイベントも「スケジュール」の配置操作で確認でき、作り直す必要はありません。問題用・参加者用ロールが開催基盤の設定やデータへ到達する可能性があり、別リージョンでも隔離されません。第三者が参加する本格開催には別アカウントを推奨します。同じ競技者アカウントの別 region に複数チームを配置できますが、global IAM は共有され、問題ごとの権限確認が必要です。Cryptography Battle は得点を奪う機能を無効にした native 版なら競技者アカウント不要で、有効にすると AWS 版を維持します。

catalog pin のない旧 Lite 環境は、resource / schema の検査後、bootstrap・source upload・配置の前に、進行中の大会がないことを初回だけ明示確認します。開催中の大会は完了まで配置済みの版で継続してください。大会が残っていないことを運用者が確認してから対話で承認し、非対話の更新には `CLOUD_ARGS="--confirm-no-active-events"` を使います。通常の `--yes` ではこの確認を省略できません。legacy catalog key だけでは安全な更新を証明できず、過去のデータも自動移行しません。新規環境と復旧済み環境は通常の `make deploy` で自動配置します。

Turso の大会データだけを初期化する場合は、`make turso-clear ENV=development` を使います。選択した環境の `CDK_PARAM_TURSO_DATABASE_URL` に接続します。プロセスから継承した `TURSO_AUTH_TOKEN` が空でなければ直接接続し、未設定または空白だけなら設定済みの SSM SecureString から既存のトークンを取得します。直接接続では AWS アカウント・リージョン・プロファイルは不要で、AWS スタックの削除後も実行できます。直接接続用のトークンはプロセス環境から渡し、`.env`・コマンド引数・ログには含めないでください。`.env` のトークンは無視します。`--credentials direct` または `--credentials ssm` の明示指定を優先し、認証失敗後に別の認証元で再試行することはありません。`CLOUD_ARGS="--plan"` で対象と大会データのテーブルを読み取り確認し、削除には対話での承認か `CLOUD_ARGS="--yes"` が必要です。アカウント・SAML 設定、feature flag、管理者監査ログ、スキーマ・migration・無関係なテーブルを保持します。先に書き込みを停止し、問題環境の Teardown を完了してください。AWS や Docker のリソースは削除しません。SSM から取得する場合は、対応する `ACCOUNT_ID`・`AWS_REGION` と `CDK_PARAM_TURSO_AUTH_TOKEN_PARAMETER_NAME` の設定、および対象パラメータ ARN の `ssm:GetParameter` 権限が必要です。カスタマーマネージド KMS キーを使う場合は、そのキーの `kms:Decrypt` 権限も必要です。`make turso-reset` は、大会データに加えてアカウント・IdP・接続・feature flag・管理者監査ログなど、対象の既知テーブル内の管理データをすべて消去します。スキーマ・migration・無関係なテーブルと設定ファイルは保持します。SSM パラメータと Turso データベース自体も保持します。reset は SSM でトークンを取得するほか、有効な AWS 認証情報で STS にアカウントを確認します。この `GetCallerIdentity` に明示的な IAM 権限の付与は不要です。[単独初期化の詳細](./infrastructure/README.md#standalone-turso-data-reset)を参照してください。

AWS に接続せずヘルプを見るには、`make deploy CLOUD_ARGS="--help"` または `make destroy CLOUD_ARGS="--help"` を使います。

## 運用費用

| 開催方法 | 確認する費用・容量 |
| --- | --- |
| ローカル | 手元の PC・ディスク・Docker の容量。Cryptography Battle はホストのプロセスと SQLite で動作 |
| AWS | 基盤サービス・AWS Secrets Manager のシークレット 1 件・選択した DB・問題のリソース・保持データ。コンソール pipeline は CodeBuild も使用 |

利用料金がゼロになることは保証しません。

## 自分の問題を追加する

問題の正本は [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge) です。カタログへの追加には、そのリポジトリの作問・検証手順を使います。作問のためにプラットフォームを fork する必要はありません。

`catalog-sources.json` にリポジトリ URL とブランチ（`url` と `ref`）を指定します。標準は TenkaCloudChallenge の `main` ブランチです。`make local` と `make deploy` はビルド前に指定ブランチを取得します。別の設定を使うときは、どちらのコマンドにも `CATALOG_SOURCES=my-catalogs.json` を指定できます。

起動・デプロイのたびに設定ブランチを解決します。取得に失敗した場合は原因を表示して停止し、古いキャッシュで続行しません。`--no-build` でも取得し、画面の再ビルドが必要なら起動を拒否します。稼働中の host へ反映するには再起動または再デプロイが必要です。手動のビルド準備には `make catalog-download catalog-prepare` を使えます。

解決済み commit と内容の digest は `.tenkacloud/catalog-store/selected.json` に記録します。取得するのは設定した取得元だけで、旧カタログは再取得しません。保存済み大会の問題定義・進捗・画面には既存のローカル snapshot を使い、新規大会の問題としては表示しません。環境を移す場合も必要な資材を保持してください。失われた旧版を自動復元する機能はありません。

CI はカタログを取得せず、`scripts/problem-pack/test/fixtures/ci-catalog` の固定の入力でテストします。通常起動は `catalog-sources.json` を直接使います。別の固定版取得コマンドや、commit するカタログ lock、カタログ更新 PR の仕組みはありません。

再利用する問題や非公開コンテンツは、Problem Pack として作成し、オフラインで検証し、そのまま開催に使えます。

```bash
tenkacloud pack init ./my-pack
tenkacloud pack validate ./my-pack
tenkacloud pack test ./my-pack
tenkacloud start --catalog ./my-pack
```

checkout では、`make local-build` のあとに `ARGS="./my-pack"` を付けた `make pack-init`、`make pack-validate`、`make pack-test` も使えます。ほかの問題と一緒に開催するときは、`catalog-sources.json` に書きます。[pack チュートリアル](./apps/developer-portal/src/app/developers/docs/tutorials/first-pack/page.ja.mdx) · [外部 Git pack の手順](./scripts/problem-pack/README-external-git-pack.md)

## よくある質問

**CTF の基盤ですか?** CTF 型のフラグ問題に加え、実際の AWS リソースをデプロイする演習、Docker 演習、リアルタイムのバトルも開けます。CTFd を使っている場合は、[CTFd プラグイン](./integrations/ctfd/README.md)から TenkaCloud の Docker 演習を起動できます。

**GameDay のような大会を自分で開けますか?** はい。開催者が問題を選び、チームを作り、ローカルまたは AWS で好きな日程に開催できます。

**AWS アカウントは必要ですか?** ローカル開催と組み込みの Cryptography Battle には不要です。AWS での開催と AWS リソースを使う演習には必要で、外部の参加者がいる大会では別の競技者アカウントも必要です。

**対応しているクラウドは?** 基盤はローカルか AWS に置けます。クラウドの演習は AWS で動きます。Google Cloud・Azure・さくらのクラウドと、複数クラウドにまたがる演習は開発中で、大会での動作はまだ確認できていません。

**無料ですか?** ソフトウェアは Apache-2.0 です。クラウドの利用料は開催者の負担です。[運用費用](#運用費用)を参照してください。

## ドキュメント

| やりたいこと | 参照先 |
| --- | --- |
| 大会を開く | [計画と運用](./apps/developer-portal/src/app/developers/docs/operate/run-an-event/page.ja.mdx) |
| AWS 基盤の配置・撤収 | [配置ガイド](./DEPLOYMENT_GUIDE.md) |
| 主催者用 Terraform CLI を試す | [Terraform 演習の実行基盤（実験段階、host・採点は未接続）](./docs/terraform-exercises.md) |
| 競技者アカウントの準備 | [アカウント導入手順](./infrastructure/templates/README.md) |
| LLM に作業を依頼する | [LLM の入口](./landing/llms.txt) · [タスク別ガイドとコードマップ](./landing/llms-full.txt) |
| 設計を理解する | [アーキテクチャ](./docs/architecture/README.md) · [編集可能な AWS 構成図](./docs/architecture/diagrams/system-architecture.drawio) |
| 質問する | [GitHub Discussions](https://github.com/susumutomita/TenkaCloud/discussions) (公開) |

## 開発

[CONTRIBUTING.md](./CONTRIBUTING.md)、[AGENTS.md](./AGENTS.md)、[開発者マニュアル](./apps/developer-portal/src/app/developers/docs/manual/developer/page.ja.mdx)を参照してください。

```bash
make install
make test
make lint
make before-commit
```

開発中は変更に対応する検証を実施し、commit 前に `make before-commit` を通します。lint と、変更したファイルに関係するテストを流します。全テストは CI が流します。

## ビジョン

自分で練習し、チームで競う。再利用できる問題をコミュニティーで共有し、開催者が自分たちの大会を組み立てられるようにします。

## 設計の書籍

[自分で作るクラウド競技](https://zenn.dev/bull/books/cloud-competition) · [Build Your Own Cloud Competition](https://leanpub.com/build-your-own-cloud-competition).
書籍は設計の背景を説明します。現行挙動の正本はこのリポジトリです。

## ライセンス

[Apache License 2.0](./LICENSE)。TenkaCloud は独立したオープンソースプロジェクトで、AWS との提携はありません。
