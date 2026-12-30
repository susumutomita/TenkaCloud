<!-- markdownlint-disable MD033 -->
<div align="center">

[English](./README.md) | **日本語**

# TenkaCloud

**社員のクラウド研修を、実践型に。**<br>
手を動かして、成果は点数で見える。

<a href="https://tenkacloud.com/videos/lp/tenkacloud-60s.mp4">
  <img src="./docs/assets/lp-60s/tenkacloud-60s-preview.gif" alt="1 分でわかる TenkaCloud: 参加者ポータルで解いて得点する → PC 1 台で大会を開く → 同じ問題をローカルの Simulator で解く" width="800">
</a>

[Web サイト](https://tenkacloud.com/?lang=ja) · [デモ](https://tenkacloud.com/play/?lang=ja) · [マニュアル](https://tenkacloud.com/docs/index.ja.html)

[![CI](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml/badge.svg)](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](./LICENSE)

<a href="https://www.producthunt.com/products/tenkacloud?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-tenkacloud" target="_blank" rel="noopener noreferrer"><img alt="TenkaCloud - Open-source cloud competitions on real AWS accounts | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1209524&amp;theme=light&amp;t=1785406694086"></a>

</div>

TenkaCloud は、GameDay 型のチーム戦や CTF 型の問題で、ハンズオンのクラウド競技会を開くための OSS です。Rust で書かれていて、1 つの実行ファイルで動きます。自分の PC でもクラウドでも開催できます。

**大会に招待された方へ:** 必要なのは、開催者から受け取る URL とチームキーだけです。

## ローカルで試す (AWS 不要)

macOS か Linux で、[Homebrew](https://brew.sh/ja/) を使って入れます。

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud
```

ブラウザーでサインイン済みの主催者画面が開きます。開かないときは、ターミナルの Organizer リンクを開いてください。10 分以内に 1 回だけ使えます。その後は主催者キーで入れます。自分でリンクを開く場合は `tenkacloud start --no-browser` で起動します。

`Cannot listen on 127.0.0.1:5175` と出たら、ほかのプログラムがそのポートを使っています。`tenkacloud start --participant-port 5176` で起動してください。

[最初の大会の開き方と、ソースからビルドする方法](./docs/site/getting-started/page.ja.mdx)

## クラウドで開催する

自分の AWS アカウントに TenkaCloud を置きます。データは [Turso](https://turso.tech) のデータベースに入ります。Cloudflare に置くこともできます。

### 1. 必要なものを入れる

macOS でも Linux でも [Homebrew](https://brew.sh/ja/) (下の `brew` コマンド) を使います。入っていなければ先に入れ、最後に表示されるコマンドも実行してください。

macOS では、次を実行します。最後に Docker の画面が開くので、案内に従って起動します。

```bash
brew install llvm awscli tursodatabase/tap/turso
brew install --cask docker-desktop
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
open -a Docker
```

Linux (Debian、Ubuntu) では、次を実行します。Docker は要りません。

```bash
sudo apt install git build-essential clang musl-tools
brew install awscli tursodatabase/tap/turso
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

`curl` の行は、TenkaCloud のビルドに使う [Rust](https://rustup.rs) を入れます。質問には、そのまま Enter で答えます。

### 2. AWS にサインインする

TenkaCloud を置く AWS アカウントに、AWS CLI でサインインします。ほかのものが入っていないアカウントを使ってください。

```bash
aws login
```

### 3. 配置する

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make deploy
```

1. 最初にビルドします。初回は 10 分以上かかることがあります。
2. 初回だけブラウザーが開くので、Turso にサインインします。アカウントもここで作れます。
3. 配置先の AWS アカウント、作るもの、料金の目安が出ます。`y` と答えると配置が始まります。答えるまで AWS には何も作りません。
4. 主催者の URL (`Organizers`)、参加者の URL (`Participants`)、主催者キーが出ます。主催者の URL を開き、主催者キーでサインインします。

次は、[大会の開き方](./docs/site/operate/run-an-event/page.ja.mdx)へ進みます。

- 最初の配置で表示される**鍵ファイルは、必ずバックアップする**。
- **プレビュー**である。実際の AWS と Turso で、配置と削除は確かめた。1 チームの小さな大会も開いた。Cloudflare は未検証である。
- クラウドの利用料金がかかる。

### 更新と削除

どちらも、`TenkaCloud` のディレクトリで実行します。

| したいこと | コマンド |
| --- | --- |
| 最新の問題を使う | `make deploy` |
| TenkaCloud を更新する | `git pull` の後に `make deploy`。データと URL は残る |
| 削除する | `make destroy`。データベースと鍵ファイルは残る |

### Cloudflare に置く

`make deploy TO=cloudflare` なら、同じサービスが Cloudflare Workers で動き、データは Cloudflare のデータベース D1 に入ります。Turso は要らず、[無料プラン](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan)（英語）に収まるように作ってあります。先に Cloudflare の API トークンが要ります。[Cloudflare に置く手順](./docs/site/operate/deploy-paths/page.ja.mdx#cloudflare-workers)

AWS の問題、サインイン、ほかのクラウド、バックアップ、撤収の手順は、[配置ガイド](./DEPLOYMENT_GUIDE.md)（英語）にあります。

## 関連する文書

- [大会の運営](./docs/site/operate/run-an-event/page.ja.mdx) · [問題の選び方](./docs/site/operate/use-existing-pack/page.ja.mdx) · [問題の作り方](./docs/site/manual/problem-author/page.ja.mdx)
- [単一の実行ファイルと AWS Simulator](./docs/local-host.ja.md) · [AI エージェント向けの MCP サーバー](./docs/mcp.md)（英語） · [CTFd プラグイン](./integrations/ctfd/README.md)
- [アーキテクチャ](./docs/architecture/README.md) · [開発に参加する](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions)

[Apache License 2.0](./LICENSE)。TenkaCloud は独立したプロジェクトで、Amazon Web Services, Inc. との提携・承認・後援の関係はありません。
