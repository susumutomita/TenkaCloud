# 1 台の PC で開催する：詳細

[English](./local-host.md)

起動、停止、バックアップ、ほかの端末からの参加は[自分の PC で始める](./site/getting-started/page.ja.mdx)に、大会の進め方は[大会を開く](./site/operate/run-an-event/page.ja.mdx)にあります。この文書には、そこにないことだけを載せます。すべての指定は `tenkacloud help` で確認できます（英語）。

ブラウザーでサインイン済みの主催者画面が開きます。ターミナルの最後には、次にすることが並びます。ブラウザーが開かないときは、そこにあるリンクを開いてください。10 分以内に 1 回だけ使えます。その後は主催者キーで入れます。自分でリンクを開く場合は `tenkacloud start --no-browser` で起動します。

## `make local` に必要なもの

| PC | 入れるもの |
| --- | --- |
| macOS | Git と Make（`xcode-select --install`）、LLVM（`brew install llvm`）、[Rust](https://rustup.rs) |
| Linux、Windows の WSL2 | Git、Make、C コンパイラ（Debian と Ubuntu では `sudo apt install git build-essential`）、[Rust](https://rustup.rs) |

Docker と Compose は Docker の問題にだけ、QEMU は[サーバーを使う問題](#サーバーを使う問題)にだけ必要です。Linux で `make tenkacloud` と `make deploy` を使うときは、`musl-gcc` も要ります（`sudo apt install musl-tools`）。

## 単一の実行ファイル

`brew install susumutomita/tap/tenkacloud` で、最新の[リリース](https://github.com/susumutomita/TenkaCloud/releases)の実行ファイルが入ります。`make tenkacloud` は、画面と問題が入った実行ファイル `rust/target/release/tenkacloud` を作ります。

- **動く場所:** ビルドした PC と同じ種類の CPU を使う、Linux（ディストリビューションは問わない）か macOS。そこには Git も Rust も要らない。
- **データの場所:** `~/.local/share/tenkacloud`。macOS では `~/Library/Application Support/TenkaCloud`。
- **コマンド:** `tenkacloud start`、`down`、`reset`、`clear` が、`make local`、`make down`、`make local-reset`、`make local-clear` に当たる。

## 内蔵の Simulator で動かす AWS の問題

この PC だけで参加するときは、AWS の問題を [TenkaCloudSimulator](https://github.com/susumutomita/TenkaCloudSimulator) で動かします。正式版の 1 つが実行ファイルに入っているので、追加のインストールやダウンロードは要りません。AWS にはつながりません。`--lan`、VPN、プロキシ、公開アドレスを使うときは、Simulator は動きません。使わないときは `--no-simulator` を付けます。

両方の Simulator を同梱した版では、`tenkacloud start --details` で起動すると、新しい大会で使う版が出ます。主催者は大会画面で保存済みの版を確認できます。問題 ID とディレクトリ全体の SHA-256 が[検証済み一覧](../rust/crates/cli/verified-simulators.json)に一致する問題は Rust 版で動きます。ほかの AWS の問題とアプリは Go 版で動きます。Go 版だけを同梱した版は従来どおり Go 版を使います。

Go 版の状態は `simulator/practice.db`、Rust 版の状態は `simulator-rust/practice.db` に保存します。更新時には両方を残してください。一覧が変わっても既存の大会は保存した版を使い続けます。起動に失敗したらその版を復旧して再起動してください。別の版に自動で切り替わることはありません。履歴を消す前に `tenkacloud clear --plan` で両方の削除対象を確認できます。`--simulator-binary` を指定するとホスト全体で指定の実行ファイルを使います。保存済みの大会に同梱の Rust 版が必要な場合は、指定の実行ファイルを起動する前に停止します。大会を再開するには指定を外してください。別の実行ファイルを試す場合は `--data` で別のディレクトリを指定してください。

選べるのは、テンプレートのリソースをすべて TenkaCloudSimulator が作れて、参加者が使うサービスもすべてそこにある問題です（Hello World など）。ほかの問題は、足りないものと一緒に、主催者の **Problems** ページに出ます。

使うには、**クラウド連携**で**連携を追加**、**追加**の順に選び、**接続を確認**を押します。模擬アカウント `000000000000` に、ロール `TenkaCloud-SimulatorDeploy-Role` でつながります。TenkaCloud は、これらの問題に必要な権限だけを付けて、このロールを作ります。

模擬アカウントの全体を見るときは、`tenkacloud start --details` で **AWS Simulator** として出るアドレスの `/_simulator/console/` を開き、ファイル `simulator-token` のトークンでサインインします。このトークンがあれば何でもできるので、ほかの人には渡さないでください。

TenkaCloudSimulator は別のプロセスで動き、TenkaCloud が起動して止めます。別の版を使うときは、起動するときに `--simulator-binary <その実行ファイル>` を付けます。データのディレクトリの `simulator` には、次のものがあります。

- `practice.db`: 模擬アカウント。TenkaCloud を止めても残る。別の版の TenkaCloudSimulator が初めて開く前に、`practice.db.<版>.bak` へコピーする。
- `simulator-token`: トークン。
- `bin`: 展開した TenkaCloudSimulator（約 115 MB）。起動のたびに検査し、変わっていれば展開し直す。

**TenkaCloud 3.0.0 から更新するとき:** 3.0.0 には別の小さい Simulator が入っていて、アカウントを `account.db` に保存していました。そこで準備した環境は `practice.db` にはないので、更新すると失敗と表示されます。そのイベントを撤去して、準備し直してください。すでに開始していたイベントは、撤去して新しく作り直します。

参加者が使えるものは、問題によって違います。

- **AWS CLI の認証情報:** 問題の閲覧用ロールの権限を持つ。コピーした設定は、`--endpoint-url` を付ける `aws` 関数を定義する。AWS CLI v1 1.46.3、boto3 1.43.62、AWS SDK for JavaScript 3.1161.0 で確かめた。古い SDK は `AWS_ENDPOINT_URL` を無視することがある。コマンドはこの PC で実行する。
- **AWS の画面を開く:** 上の鍵と同じ **SSO 資格情報** のページにある。TenkaCloudSimulator のコンソールを、閲覧用ロールの権限で開く。最初に出るのは、自分のチームの SSM パラメーター。[サーバーを使う問題](#サーバーを使う問題)では、**Session Manager** から自分のインスタンスのシェルを開ける。Amazon のコンソールではない。
- **Web ページ:** 自分のチームの API Gateway のページを見る。
- **サーバーのシェル:** [サーバーを使う問題](#サーバーを使う問題)で使う。本物の AWS と同じように、コンソールの **EC2** でインスタンスを選び、**Session Manager で接続** を押して開く。権限は閲覧用ロールと同じ。TenkaCloudSimulator では、1 つのインスタンスで同時に開けるシェルは 1 つ。`aws ssm start-session` は使えない。[小さい Simulator](#小さい-simulator-で動かす) のコンソールではサーバーを開けないので、そのときだけ問題のページにターミナルが出る。

`tenkacloud simulator` は、TenkaCloudSimulator だけを起動します。この PC の AWS CLI と SDK から使え、TenkaCloudSimulator の指定をすべて受け取ります。Simulator で動いた問題が、AWS では失敗することもあります。

### サーバーを使う問題

Hello World Battle などの問題では、チームごとに仮想マシンが 1 台動きます。この PC（Linux、macOS、WSL2。CPU は Intel、AMD、ARM）の QEMU で、Amazon Linux を動かします。方法は 2 つあります。TenkaCloudSimulator のほうができることが多く、小さい Simulator のほうが準備は簡単です。

仮想マシンの起動には 3〜4 分かかります。メモリーは 1 台で 1〜1.5 GB 使います。仮想マシンからは、この PC にも、ほかの機器にも、インターネットにも届きません。ただし、QEMU 自体への攻撃は防げません。ここではハードウェア仮想化を使わないので、[QEMU の開発者も安全を保証していません](https://www.qemu.org/docs/master/system/security.html)（英語）。**この PC を使わせてもよい人とだけ開催してください。**

参加者は、問題のページで「採点を始める」を押します。`http://<Ec2HostHint>` と `http://<Ec2HostHint>:8080` が登録されます。この名前は Simulator の中にだけあります。

#### TenkaCloudSimulator で動かす

仮想マシンの材料をまとめたもの（バンドル）を使います。中身は、QEMU、Amazon Linux のディスク、問題が使うソフトウェアです。TenkaCloudSimulator のリリースには入っていないので、一度だけ自分で作ります。Python 3 と Go、6 GB の空き容量が要り、約 10 分かかります。

```sh
sudo apt install qemu-system-x86 qemu-utils genisoimage   # macOS: brew install qemu
git clone --branch v0.3.7 https://github.com/susumutomita/TenkaCloudSimulator ../TenkaCloudSimulator
data="$PWD/.tenkacloud/host"                              # 単一の実行ファイルでは: そのデータのディレクトリの host
mkdir -p -m 700 "$data"
cd ../TenkaCloudSimulator
PATH="$(GOTOOLCHAIN=go1.26.11 go env GOROOT)/bin:$PATH" python3 test/battle/image/build_bundle.py --out "$data/battle-bundle"
```

次に起動すると、データのディレクトリにあるバンドルが使われ、これらの問題を選べます。別の場所に置くときは `--battle-bundle <ディレクトリ>` で指定します。

- 起動のたびに、バンドルを検査して、`/tmp` の下に展開する（約 2 GB。仮想マシン 1 台ごとに、さらに同じくらい）。これらの問題を使わないイベントでも同じ。TenkaCloud は止まるときにこれを消し、消せなかったときは場所を表示する。展開させたくないときは、バンドルをデータのディレクトリの外へ移す。
- **TenkaCloud を止める前に、これらの環境を撤去する。** 仮想マシンは TenkaCloud と一緒に終わり、そのあと TenkaCloudSimulator は、起動し直すことも削除することもできない。環境は一覧に残るが、得点は入らず、撤去も失敗する。そのときは、新しいイベントを作る。
- 仮想マシンを使えるのは、起動してから 23 時間まで。

#### 小さい Simulator で動かす

```sh
sudo apt install qemu-system-x86   # macOS: brew install qemu
TENKACLOUD_HOME=.tenkacloud rust/target/local/tenkacloud simulator prepare   # 単一の実行ファイルでは: tenkacloud simulator prepare
make local LOCAL_ARGS="--machine-disk $PWD/.tenkacloud/host/machine-disk.qcow2"
```

2 行目は、Amazon が公開しているイメージ（1.8 GB）をダウンロードして検査し、データのディレクトリに `machine-disk.qcow2` を作ります。15 分以上かかります。仮想マシンのディスクに加えた変更は、環境を撤去するまで残ります。

`--machine-disk` を付けると、TenkaCloudSimulator の代わりに、実行ファイルの中の小さい Simulator が動きます。アカウントは別で、`account.db` に残ります。使えるのは、IAM ロール、STS、CloudFormation、SSM の Parameter Store と Run Command、Python の Lambda 関数、API Gateway の Web ページ、VPC の中の EC2 インスタンスです。

### 別の Simulator

この PC で動いている別の AWS Simulator を使うときは、そのアドレスと、操作用トークンを書いた非公開のファイルを指定します。

```sh
make local LOCAL_ARGS="--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /absolute/path/to/simulator-token --simulator-region ap-northeast-1 --simulator-bootstrap"
```

- `--simulator-endpoint`、`--simulator-token-file`、`--simulator-region` は、3 つとも指定する。
- アドレスは、ループバックの IP アドレスとポートで書く。
- トークンのファイルは、TenkaCloud を起動するユーザーだけが読めるようにする（モード `0600`）。
- `HTTPS_PROXY`、`AWS_REGION`、`AWS_ENDPOINT_URL` を設定しても、ここでは何も変わらない。
- `--simulator-bootstrap` は、デプロイ用のロールを作る。ほかのものが作ったスタックやロールは上書きしない。
- TenkaCloud が起動する Simulator と同じ問題を選べる。サーバーを使う問題を選ぶには、`--battle-runtime-config` を付けて起動した TenkaCloudSimulator が要る。

## 自分のアプリケーションを問題にする

`make local LOCAL_ARGS="--application <ディレクトリ>"` で、この PC にあるアプリケーションを問題にできます。[問題を作る](./site/manual/problem-author/page.ja.mdx)を見てください。

## 招待リンク

主催者の画面でコピーするリンクは、`<参加者の URL>/login#invite=<チームのキー>` の形です。チームのキーが入っているので、そのチームにだけ送り、ログや画像に残さないでください。

## Claude Code で準備する

clone したリポジトリで `claude` を起動し、`/tenkacloud-setup` と入力します。必要なものとポートを確かめ、開催の方法を聞き、TenkaCloud をビルドして、自分のターミナルで実行する `make local` のコマンドを示します。

## Terraform の演習

Terraform のコマンドは実験段階で、大会や得点にはつながっていません。[Terraform の演習](./terraform-exercises.md)（英語）を見てください。
