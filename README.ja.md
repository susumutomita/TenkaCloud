<!-- markdownlint-disable MD033 -->
<div align="center">

[English](./README.md) | **日本語**

# TenkaCloud

**チームのクラウド研修を、実践型に。**<br>
手を動かして、成果は点数で見える。

<a href="https://tenkacloud.com/videos/lp/tenkacloud-60s.mp4">
  <img src="./docs/assets/lp-60s/tenkacloud-60s-preview.gif" alt="1 分でわかる TenkaCloud: 参加者ポータルで解いて得点する → PC 1 台で大会を開く → 同じ問題をローカルの Simulator で解く" width="800">
</a>

[Web サイト](https://tenkacloud.com/?lang=ja) · [デモ](https://tenkacloud.com/play/?lang=ja) · [マニュアル](https://tenkacloud.com/docs/index.ja.html)

[![CI](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml/badge.svg)](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](./LICENSE)
![GitHub last commit (by committer)](https://img.shields.io/github/last-commit/susumutomita/TenkaCloud)
![GitHub top language](https://img.shields.io/github/languages/top/susumutomita/TenkaCloud)
![GitHub pull requests](https://img.shields.io/github/issues-pr/susumutomita/TenkaCloud)
![GitHub code size in bytes](https://img.shields.io/github/languages/code-size/susumutomita/TenkaCloud)
![GitHub repo size](https://img.shields.io/github/repo-size/susumutomita/TenkaCloud)

<a href="https://www.producthunt.com/products/tenkacloud?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-tenkacloud" target="_blank" rel="noopener noreferrer"><img alt="TenkaCloud - Open-source cloud competitions with problems you write | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1209524&amp;theme=light&amp;t=1785406694086"></a>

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

`make local` に必要なものと [Turso のコマンド](https://docs.turso.tech/cli/installation)を入れ、AWS CLI でサインインします。macOS では Docker も起動し、Linux では `musl-tools` も入れます。それから次を実行します。

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make deploy
```

初回だけ、ブラウザーで Turso にサインインします。配置先の AWS アカウントと作るものを表示し、1 回だけ確認してから配置します。最後に 2 つの URL と主催者キーが出ます。問題や TenkaCloud を更新したら、もう一度 `make deploy` で反映します。`make destroy` で削除できます。`make deploy TO=cloudflare` なら、同じサービスが Cloudflare Workers で動き、データは Cloudflare のデータベース D1 に入ります。Turso は要らず、[無料プラン](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan)（英語）に収まるように作ってあります。

2 回目からは、今の主催者キーか会社のサインインで入れます。キーがなければ、最後に出るコマンド（通常は `tenkacloud reset aws` か `tenkacloud reset cloudflare`）を実行します。確認に同意すると、選んだ組織の主催者全員がサインアウトし、本人の端末にだけ新しいキーが出ます。AWS の既定のリージョンが使えず、ほかに使えるリージョンが 1 つだけなら、デプロイもキーの出し直しもそこを使います。

- 最初の配置で表示される**鍵ファイルは、必ずバックアップする**。
- **プレビュー**である。実際の AWS と Turso で、配置と削除は確かめた。1 チームの小さな大会も開いた。Cloudflare は未検証である。
- クラウドの利用料金がかかる。

AWS の問題、サインイン、ほかのクラウド、バックアップ、撤収の手順は、[配置ガイド](./DEPLOYMENT_GUIDE.md)（英語）にあります。

## 関連する文書

- [大会の運営](./docs/site/operate/run-an-event/page.ja.mdx) · [問題の選び方](./docs/site/operate/use-existing-pack/page.ja.mdx) · [問題の作り方](./docs/site/manual/problem-author/page.ja.mdx)
- [単一の実行ファイルと AWS Simulator](./docs/local-host.ja.md) · [AI エージェント向けの MCP サーバー](./docs/mcp.md)（英語） · [CTFd プラグイン](./integrations/ctfd/README.md)
- [アーキテクチャ](./docs/architecture/README.md) · [開発に参加する](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions)

[Apache License 2.0](./LICENSE)。TenkaCloud は独立したプロジェクトで、Amazon Web Services, Inc. との提携・承認・後援の関係はありません。
