# ローカル開催の詳細

[English](./local-host.md)

最初の大会の開き方、別の端末からの参加、停止と再開は[はじめに](./site/getting-started/page.ja.mdx)、大会の運営は[開催者マニュアル](./site/manual/organizer/page.ja.mdx)にあります。この文書には、そこにない内容だけを載せます。すべての指定は `tenkacloud help` で確認できます。

## 単一の実行ファイル

`make tenkacloud` は、画面と問題を含む実行ファイル `rust/target/release/tenkacloud` を作ります。

- **ビルドに要るもの:** Linux では `musl-gcc`（Debian と Ubuntu では `sudo apt install musl-tools`）、macOS では LLVM（`brew install llvm`）。
- **動かす PC:** OS と CPU が同じなら、Linux のディストリビューションは問わない。Git・Bun・Node・Rust は要らない。Docker は Docker 問題を使うときだけ要る。
- **データの場所:** `~/.local/share/tenkacloud`。macOS では `~/Library/Application Support/TenkaCloud`。
- **操作:** `make down`・`make local-reset`・`make local-clear` に当たるのは、`tenkacloud down`・`tenkacloud reset`・`tenkacloud clear`。

## 内蔵の Simulator で動かす AWS の問題

同じ PC だけで開催するときは、AWS の問題を内蔵の AWS Simulator で動かします。Simulator は実行ファイルに含まれているので、追加のダウンロードや起動は要りません。AWS には接続しません。

使える問題は、Hello World、Lambda Settings Viewer（`lambda-settings-viewer`）、kintone の受付アプリ（`kintone-aruaru`）、Hello World Battle（`hello-world-battle`）の 4 つです。ほかの AWS の問題は表示しません。この 4 問に必要な範囲で、IAM ロール、STS、CloudFormation、SSM の Parameter Store と Run Command、Lambda の Python 関数、API Gateway の Web ページ、VPC 内の EC2 を備えています。

模擬アカウントとその秘密鍵は、データディレクトリの `simulator` に保存し、再起動後も使います。LAN・公開・プロキシー・VPN での開催には Simulator がありません。使わないときは `make local LOCAL_ARGS="--no-simulator"` で起動します。

ホストは、4 問に必要な最小の権限を持つデプロイ用ロールを作り、自分の ExternalId だけを信頼させます。開催者の画面でアカウント `000000000000` とロール `TenkaCloud-SimulatorDeploy-Role` を登録し、検証してください。大会の作成から撤収までの操作は AWS と同じです。

参加者が使えるものは、問題によって違います。

- **CLI の認証情報:** 問題の閲覧用ロールの一時キーと、Simulator のアドレスを表示する。コピーした設定は、`--endpoint-url` を付ける `aws` 関数をそのシェルに定義し、`NO_PROXY` にループバックのホストを加える。AWS CLI v1 1.46.3、boto3 1.43.62、AWS SDK for JavaScript 3.1161.0 で確認した。古い SDK は `AWS_ENDPOINT_URL` を無視することがある。コマンドはホストと同じ PC で実行する。
- **Open Simulator Console:** 1 回限りのコードでサインインし、自分のチームの SSM パラメーターをブラウザーで見る。AWS のコンソールではない。
- **Web ページ:** 自分のチームの API Gateway のページだけを、演習用のポートで中継する。
- **ターミナル:** サーバーがある問題では、自分のチームのインスタンスのシェルをポータルで開く。権限は閲覧用ロールと同じである。

`tenkacloud simulator` を実行すると、同じ Simulator だけを起動し、この PC の AWS CLI や SDK から使えます。Simulator で成功しても、AWS で動くことの証明にはなりません。

### Hello World Battle

この問題は、チームごとに仮想マシンを使います。ホストの PC（Linux または macOS、amd64 または arm64。Windows では WSL2）の QEMU で、Amazon Linux を動かします。最初に 1 回だけ、次の準備をします。

```sh
sudo apt install qemu-system-x86   # macOS: brew install qemu
TENKACLOUD_HOME=.tenkacloud rust/target/local/tenkacloud simulator prepare   # 単一の実行ファイルでは: tenkacloud simulator prepare
```

2 行目は、Amazon が公開しているイメージ（1.8 GB）をダウンロードして検査し、問題に必要なものを加えて、データディレクトリに `machine-disk.qcow2` を作ります。15 分以上かかります。次の起動から、この問題を選べます。ディスクを別の場所に置いたときは `--machine-disk <file>` で指定します。

QEMU は CPU を模擬するので、仮想マシンの起動に約 3 分かかります。メモリーは 1 台で約 1 GB（最大 1.4 GB）使います。ディスクの変更は、環境を撤収するまでデータディレクトリに残ります。

仮想マシンの通信はホストのプロセスで終わり、この PC にも、ほかの機器にも、インターネットにも届きません。ただし、QEMU 自体への攻撃は防げません。ここではハードウェア仮想化を使わないため、[QEMU の開発者も安全を保証していません](https://www.qemu.org/docs/master/system/security.html)。**この PC を使わせてもよい相手とだけ開催してください。**

参加者は、問題の指示どおりに `http://<Ec2HostHint>` と `http://<Ec2HostHint>:8080` を登録します。この名前は Simulator の中だけで使えます。障害は `TenkaCloud-SimulatorCommand-Role` で起こします。このロールにできるのは、この問題のインスタンスへ `AWS-RunShellScript` を送ることだけです。

### 別の Simulator を使う

この PC で動いている別の AWS Simulator を使うときは、アドレスと、操作用トークンを書いた非公開ファイルを指定します。

```sh
make local LOCAL_ARGS="--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /absolute/path/to/simulator-token --simulator-region ap-northeast-1 --simulator-bootstrap"
```

- `--simulator-endpoint`・`--simulator-token-file`・`--simulator-region` は、3 つとも指定する。
- アドレスは、ループバックの IP アドレスとポートで書く。
- トークンのファイルは、ホストを動かすユーザーだけが読めるようにする（モード `0600`）。
- `HTTPS_PROXY` があってもプロキシーは使わない。`AWS_REGION` や `AWS_ENDPOINT_URL` だけを設定しても、何も変わらない。
- `--simulator-bootstrap` はデプロイ用ロールを作る。ほかで作られたスタックやロールは上書きしない。
- 別の Simulator の仮想マシンには届かないので、Hello World Battle は使えない。

## 自分のアプリを問題にする

```sh
make local LOCAL_ARGS="--application /absolute/path/to/application"
```

アプリ自身の起動コマンド（Makefile の `local` ターゲット、または `package.json` の `local` スクリプト）で起動し、大会につなぎます。アプリのファイルは変更しません。最初の起動で作る下書きに、問題文・配点・判定方法を書いてください。アプリは自分の権限で動くため、信頼できるものだけを使ってください。同じ PC での開催だけで使えます。詳しくは[問題作成者マニュアル](./site/manual/problem-author/page.ja.mdx)にあります。

## 招待リンク

開催者の画面でコピーする招待リンクは、`<参加者URL>/login#invite=<チームキー>` の形です。リンク自体が秘密です。本人にだけ渡し、公開ログや画像に含めないでください。

## Claude Code で準備する

clone したリポジトリで `claude` を起動し、`/tenkacloud-setup` と入力します。環境とポートを確かめ、開催の目的を聞いて `make install` を実行し、自分の端末で実行する `make local` のコマンドを組み立てます。

## Terraform の演習

開催者用の Terraform コマンドは実験段階で、開催や採点にはつながっていません。[Terraform の演習](./terraform-exercises.md)を参照してください。
