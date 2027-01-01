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

## どこで大会を開くか

| 場所 | よいところ | 要るもの | 使わない月の料金 | 試した範囲 |
| --- | --- | --- | --- | --- |
| **自分の PC** | アカウントがなくても始められる | macOS か Linux の PC | 0 | 大会を最後まで |
| **[AWS](./docs/site/operate/deploy-paths/page.ja.mdx#aws-lambda)** (Lambda) | サーバーを置かないので、使わない間はほとんどかからない | AWS と [Turso](https://docs.turso.tech/cli/installation) のアカウント | ほぼ 0 | プロジェクト所有者が 2027 年 1 月 1 日に実際の AWS で v3.3.0 の `tenkacloud deploy aws` から大会 1 件の作成・削除まで確認 |
| **[Cloudflare](./docs/site/operate/deploy-paths/page.ja.mdx#cloudflare-workers)** (Workers) | データベースも含めて、アカウント 1 つで済む | Cloudflare のアカウント | 0 ([無料プラン](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan)) | 手元の試験で、大会を最後まで。本物の Cloudflare ではまだ |
| **[Google Cloud](./docs/site/operate/deploy-paths/page.ja.mdx#google-run)** (Cloud Run) | URL が付くので、ドメインが要らない | Google Cloud と Turso のアカウント、Terraform | 約 47 米ドル | 手元のコンテナーで、大会を最後まで。本物の Google Cloud ではまだ |
| **[Azure](./docs/site/operate/deploy-paths/page.ja.mdx#azure-apps)** (Container Apps) | 主催者の画面を開ける IP アドレスを絞れる | Azure と Turso のアカウント、Azure CLI | 約 27〜79 米ドル | 手元のコンテナーで、大会を最後まで。本物の Azure ではまだ |
| **[さくらのクラウド](./docs/site/operate/deploy-paths/page.ja.mdx#sakura-server)** (サーバー) | 国内の事業者のクラウドで動かせる | さくらのクラウドと Turso のアカウント、ドメイン | サーバー 1 台分 | 手元のコンテナーで、大会を最後まで。本物のさくらのクラウドではまだ |
| **[自分のサーバー](./docs/site/operate/deploy-paths/page.ja.mdx#linux-server)** (Linux) | 今あるサーバーを使える | Linux サーバー、Turso のアカウント、ドメイン | サーバー 1 台分 | 手元のコンテナーで、大会を最後まで。本物のサーバーではまだ |

Turso はデータベースのサービスで、無料プランで始められます。料金は 2026 年 12 月の定価からの計算です。

AWS を使う問題を出すときは、これとは別に、問題の環境を作る [AWS アカウントをチームごとにつなぎます](./DEPLOYMENT_GUIDE.md)。Docker を使う問題は、自分の PC で開く大会だけで使えます。

## 自分の PC で開く

![この問題で遊ぶを押して Hello World を開く](./docs/assets/readme/local.ja.gif)

macOS か Linux で、[Homebrew](https://brew.sh/ja/) を使って入れます。

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud
```

ブラウザーで、サインイン済みの問題の一覧が開きます。問題を選んで **この問題で遊ぶ** を押してください。ターミナルの最後には、次にすることと、ブラウザーが開かないときのリンクが出ます。リンクは 10 分以内に 1 回だけ使えます。その後は主催者キーで入れます。

ポートが使われているときは、別のポートで起動するコマンドがターミナルに出ます。

[最初の大会の開き方](./docs/site/getting-started/page.ja.mdx)

## クラウドで開催する

![模擬 AWS で料金を確認し、主催者の画面を開く](./docs/assets/readme/deploy.ja.gif)

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud deploy aws
```

Cloudflare なら `tenkacloud deploy cloudflare` です。`y` と答えるまで、クラウドには何も作りません。

初回のデプロイで表示される鍵ファイルは必ずバックアップしてください。

次のクラウド用のキー再発行コマンドは v3.3.0 では使えません。

2 回目からは、今の主催者キーか会社のサインインで入れます。キーがなければ、最後に出るコマンド（通常は `tenkacloud reset aws` か `tenkacloud reset cloudflare`）を実行します。確認に同意すると、選んだ組織の主催者全員がサインアウトし、本人の端末にだけ新しいキーが出ます。AWS の既定のリージョンが使えず、ほかに使えるリージョンが 1 つだけなら、デプロイもキーの出し直しもそこを使います。

[更新、削除、ほかの場所の手順](./docs/site/operate/deploy-paths/page.ja.mdx)

## AI エージェントに任せる

Claude Code や Codex に、次の文を貼ります。自分の PC で開くときは「私の PC で動かして」に変えます。

```text
https://github.com/susumutomita/TenkaCloud/blob/main/docs/agent-setup.md を読んで、TenkaCloud を私の AWS にデプロイして。
```

## 関連する文書

| したいこと | 読むもの |
| --- | --- |
| 大会を開く | [大会の運営](./docs/site/operate/run-an-event/page.ja.mdx) · [問題の選び方](./docs/site/operate/use-existing-pack/page.ja.mdx) · [CTFd プラグイン](./integrations/ctfd/README.md) · [単一の実行ファイルと AWS Simulator](./docs/local-host.ja.md) · [AI エージェント向けの MCP サーバー](./docs/mcp.md)（英語） |
| 自分の問題を作る | [問題の作り方](./docs/site/manual/problem-author/page.ja.mdx) |
| 質問する、開発に参加する | [アーキテクチャ](./docs/architecture/README.md) · [開発に参加する](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions) |

[Apache License 2.0](./LICENSE)。TenkaCloud は独立したプロジェクトで、Amazon Web Services, Inc. との提携・承認・後援の関係はありません。
