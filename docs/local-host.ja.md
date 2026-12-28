# 1 台の PC で開催する：詳細

[English](./local-host.md)

起動、停止、バックアップ、ほかの端末からの参加は[自分の PC で始める](./site/getting-started/page.ja.mdx)に、大会の進め方は[大会を開く](./site/operate/run-an-event/page.ja.mdx)にあります。この文書には、そこにないことだけを載せます。すべての指定は `tenkacloud help` で確認できます（英語）。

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

この PC だけで参加するときは、AWS の問題を、実行ファイルに入っている AWS の Simulator で動かします。AWS にはつながりません。`--lan`、VPN、プロキシ、公開アドレスを使うときは、Simulator は動きません。使わないときは `--no-simulator` を付けます。

Simulator には、IAM ロール、STS、CloudFormation、SSM の Parameter Store と Run Command、Python の Lambda 関数、API Gateway の Web ページ、VPC の中の EC2 インスタンスがあります。これだけで動く問題（Hello World など）を選べます。ほかの問題は、足りないものと一緒に、主催者の **Problems** ページに出ます。

使うには、アカウント `000000000000` とロール `TenkaCloud-SimulatorDeploy-Role` で連携を追加し、**Verify** を押します。TenkaCloud は、これらの問題に必要な権限だけを付けて、このロールを作ります。模擬アカウントは、データのディレクトリの `simulator` に残ります。

参加者が使えるものは、問題によって違います。

- **AWS CLI の認証情報:** 問題の閲覧用ロールの権限を持つ。コピーした設定は、`--endpoint-url` を付ける `aws` 関数を定義する。AWS CLI v1 1.46.3、boto3 1.43.62、AWS SDK for JavaScript 3.1161.0 で確かめた。古い SDK は `AWS_ENDPOINT_URL` を無視することがある。コマンドはこの PC で実行する。
- **Open Simulator Console:** 自分のチームの SSM パラメーターをブラウザーで見る。AWS のコンソールではない。
- **Web ページ:** 自分のチームの API Gateway のページを見る。
- **ターミナル:** サーバーを使う問題では、自分のチームのインスタンスのシェルを、参加者の画面で開く。権限は閲覧用ロールと同じ。

`tenkacloud simulator` は、同じ Simulator だけを起動します。この PC の AWS CLI と SDK から使えます。Simulator で動いた問題が、AWS では失敗することもあります。

### サーバーを使う問題

Hello World Battle などの問題では、チームごとに仮想マシンが 1 台動きます。この PC（Linux、macOS、WSL2。CPU は Intel、AMD、ARM）の QEMU で、Amazon Linux を動かします。一度だけ、次の準備をします。

```sh
sudo apt install qemu-system-x86   # macOS: brew install qemu
TENKACLOUD_HOME=.tenkacloud rust/target/local/tenkacloud simulator prepare   # 単一の実行ファイルでは: tenkacloud simulator prepare
```

2 行目は、Amazon が公開しているイメージ（1.8 GB）をダウンロードして検査し、データのディレクトリに `machine-disk.qcow2` を作ります。15 分以上かかります。次に起動すると、これらの問題を選べます。ディスクを別の場所に置いたときは、`--machine-disk <ファイル>` で指定します。

仮想マシンの起動には約 3 分かかります。メモリーは 1 台で約 1 GB（最大 1.4 GB）使います。ディスクに加えた変更は、環境を撤去するまで残ります。

仮想マシンからは、この PC にも、ほかの機器にも、インターネットにも届きません。ただし、QEMU 自体への攻撃は防げません。ここではハードウェア仮想化を使わないので、[QEMU の開発者も安全を保証していません](https://www.qemu.org/docs/master/system/security.html)（英語）。**この PC を使わせてもよい人とだけ開催してください。**

参加者は、問題文のとおりに `http://<Ec2HostHint>` と `http://<Ec2HostHint>:8080` を登録します。この名前は Simulator の中にだけあります。

### 別の Simulator

この PC で動いている別の AWS Simulator を使うときは、そのアドレスと、操作用トークンを書いた非公開のファイルを指定します。

```sh
make local LOCAL_ARGS="--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /absolute/path/to/simulator-token --simulator-region ap-northeast-1 --simulator-bootstrap"
```

- `--simulator-endpoint`、`--simulator-token-file`、`--simulator-region` は、3 つとも指定する。
- アドレスは、ループバックの IP アドレスとポートで書く。
- トークンのファイルは、TenkaCloud を起動するユーザーだけが読めるようにする（モード `0600`）。
- `HTTPS_PROXY`、`AWS_REGION`、`AWS_ENDPOINT_URL` を設定しても、ここでは何も変わらない。
- `--simulator-bootstrap` は、配備用のロールを作る。ほかのものが作ったスタックやロールは上書きしない。
- サーバーを使う問題は選べない。

## 自分のアプリケーションを問題にする

`make local LOCAL_ARGS="--application <ディレクトリ>"` で、この PC にあるアプリケーションを問題にできます。[問題を作る](./site/manual/problem-author/page.ja.mdx)を見てください。

## 招待リンク

主催者の画面でコピーするリンクは、`<参加者の URL>/login#invite=<チームのキー>` の形です。チームのキーが入っているので、そのチームにだけ送り、ログや画像に残さないでください。

## Claude Code で準備する

clone したリポジトリで `claude` を起動し、`/tenkacloud-setup` と入力します。必要なものとポートを確かめ、開催の方法を聞き、TenkaCloud をビルドして、自分のターミナルで実行する `make local` のコマンドを示します。

## Terraform の演習

Terraform のコマンドは実験段階で、大会や得点にはつながっていません。[Terraform の演習](./terraform-exercises.md)（英語）を見てください。
