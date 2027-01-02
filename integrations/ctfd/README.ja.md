# CTFd でローカルの大会を開く

[English](README.md)

CTFd で参加者の登録と採点、順位表示を行い、TenkaCloud でチームごとの Docker 環境を用意して答えを判定します。CTFd 3.8.2 と 3.8.9 でプラグインを試験しています。実際の LAN 大会での通し確認はまだです。

## まず試す

自分だけが使う使い捨ての Linux に、下記のツールと `make`、Python 3.11 の `venv`、Chromium を入れます。Docker は同じ Linux で動かし、ホストのネットワークを共有できる必要があります。ループバックの 5174、5175、8097 を空け、先に `make local` は実行しないでください。TenkaCloud のルートで実行します。画面のない環境では `--interactive` を省きます。

```sh
make local-build
python3.11 -m venv /tmp/ctfd-trial
. /tmp/ctfd-trial/bin/activate
python -m pip install requests pexpect playwright
python rust/fixtures/ctfd_local.py rust/target/local/tenkacloud --image 3.8.9 --interactive
```

最後のコマンドが両サービスを起動し、見本 1 問を取り込み、テスト用アカウントで問題を開きます。問題のダイアログを開いたまま 1 時間以内に端末で Enter を押すと、見本の回答を提出して片付けます。再実行用にビルド、Python 環境、Docker のイメージキャッシュは残ります。

旧版は `--image 3.8.2` で試せます。指定した版の公式イメージにプラグインを加え、非公開の参加者 API に接続するためホストのネットワークを共有します。待ち受けはループバックのみです。CTFd の試験用初期設定と既知のテストユーザーを使うため、共有ホストや実データでは使わないでください。CTFd を直接動かす場合は、未設定の [CTFd 3.8.9](https://github.com/CTFd/CTFd/archive/refs/tags/3.8.9.tar.gz) を隣に展開し、`python -m pip install -r ../CTFd-3.8.9/requirements.txt` を実行して、`--image 3.8.9` を `../CTFd-3.8.9` に置き換えます。

## 初めての Linux で用意するもの

[Docker Engine と Compose](https://docs.docker.com/engine/install/)、Git、C コンパイラー、[rustup](https://rustup.rs) を用意します。公開版 v3.3.0 にはこのファイルの読み込みはありません。TenkaCloud のこのブランチを取得し、ルートで `make local` を実行して、開いたブラウザーで主催者として開始してください。[ソースから起動する手順](../../CONTRIBUTING.md)も参照できます。

[CTFd の導入手順](https://docs.ctfd.io/docs/deployment/installation/)に従い、同じホストで CTFd を直接動かします。通常のブリッジ接続のコンテナーからは、ホストのループバックに接続できません。TenkaCloud の API を外部に公開して解決しないでください。

## 準備する

1. 同じ PC で TenkaCloud と大会専用の CTFd を動かします。CTFd はサーバー側のセッションを使い、表示言語と個人戦かチーム戦かを決めます。大会中に方式を変更しないでください。
2. CTFd のプラグインの場所にこのフォルダーの `tenkacloud` をコピーします。参加者用 API の `TENKACLOUD_PARTICIPANT_URL` は通常 `http://127.0.0.1:5175/api` です。両プロセスが同じループバックを使えるようにします。API を外部に公開しないでください。
3. 主催者としてサインインし、[大会を作る](http://127.0.0.1:5174/events/new/ctfd)を開きます。Docker の問題とチームを選び、ほかの設定で CTFd の採点を選んで大会を作ります。作成後の大会画面にあるイベント ID を CTFd の `TENKACLOUD_EVENT_ID` に設定して再起動します。
4. 環境を用意して開始・終了時刻を設定し、大会の概要で「CTFd 用ファイルを保存」を押します。ヒントと解説が入っているので主催者だけで保管してください。
5. CTFd の管理画面で TenkaCloud を開き、ファイルを選んで「問題と時刻を読み込む」を押します。CTFd 全体の時刻が変わります。延長したら同じ手順で読み込み直し、両方の時刻を確認します。編集した本文と点数は残ります。

## 競技と片付け

作成時のキー一覧か、大会の「チーム」タブからチームのログインキーを確認します。チームごとに異なるキーを個別に渡します。個人戦では 1 人に 1 つです。競技者は問題を開いてキーを入力し、「環境を起動する」「環境を開く」の順で進み、答えを CTFd で提出します。再ログイン時とセッションの期限切れ時は再入力します。

複数の答えがある問題では、同じ環境を使う設問が並びます。解いた設問の解説を読めます。全体の解説は取り込みません。誤答の減点はなく、有料ヒントは所持点の範囲で開けます。

環境の停止だけではデータは残ります。大会を終了し、TenkaCloud の主催者画面の「即座に撤去」で環境を削除します。撤去の完了を確認してから、手元のホストは `make down` で停止します。CTFd の問題を消しても環境は消えません。

## プラグインだけ試す

リポジトリのルートで `sh integrations/ctfd/verify-local.sh` を実行します。Docker で 2 つの公式 CTFd イメージを使い、使い捨てのデータベースで試験します。参加者 API は合成データを返し、実際の問題環境は起動しません。
