<!-- markdownlint-disable MD033 -->
<div align="center">

**English** | [日本語](./README.ja.md)

# TenkaCloud

**Make your team's cloud training hands-on.**<br>
People learn by doing, and the results show up as scores.

<a href="https://tenkacloud.com/videos/lp/tenkacloud-60s.mp4">
  <img src="./docs/assets/lp-60s/tenkacloud-60s-preview.gif" alt="61-second TenkaCloud introduction: solve and score in the participant portal, host an event from one PC, then solve the same problem on the local Simulator" width="800">
</a>

[Website](https://tenkacloud.com/?lang=en) · [Demo](https://tenkacloud.com/play/?lang=en) · [Manuals](https://tenkacloud.com/docs/)

[![CI](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml/badge.svg)](https://github.com/susumutomita/TenkaCloud/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](./LICENSE)
![GitHub last commit (by committer)](https://img.shields.io/github/last-commit/susumutomita/TenkaCloud)
![GitHub top language](https://img.shields.io/github/languages/top/susumutomita/TenkaCloud)
![GitHub pull requests](https://img.shields.io/github/issues-pr/susumutomita/TenkaCloud)
![GitHub code size in bytes](https://img.shields.io/github/languages/code-size/susumutomita/TenkaCloud)
![GitHub repo size](https://img.shields.io/github/repo-size/susumutomita/TenkaCloud)

<a href="https://www.producthunt.com/products/tenkacloud?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-tenkacloud" target="_blank" rel="noopener noreferrer"><img alt="TenkaCloud - Open-source cloud competitions with problems you write | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1209524&amp;theme=light&amp;t=1785406694086"></a>

</div>

TenkaCloud is an open-source platform for hands-on cloud competitions, from GameDay-style team battles to CTF-style challenges. It is written in Rust and runs as one executable, on your own PC or in the cloud.

## Where to host an event

| Where | What is good about it | You need | Cost of a month without events | Tried so far |
| --- | --- | --- | --- | --- |
| **Your PC** | You can start without any account | A PC with macOS or Linux | 0 | A whole event |
| **[AWS](./docs/site/operate/deploy-paths/page.mdx#aws-lambda)** (Lambda) | No server, so it costs next to nothing while nobody uses it | Accounts at AWS and [Turso](https://docs.turso.tech/cli/installation) | Nearly 0 | On January 1, 2027, the project owner ran `tenkacloud deploy aws` with v3.3.0 on real AWS, then created and deleted one event |
| **[Cloudflare](./docs/site/operate/deploy-paths/page.mdx#cloudflare-workers)** (Workers) | One account is enough, also for the database | A Cloudflare account | 0 ([free plan](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan)) | A whole event in local tests. Not yet on real Cloudflare |
| **[Google Cloud](./docs/site/operate/deploy-paths/page.mdx#google-run)** (Cloud Run) | It comes with addresses, so you need no domain | Accounts at Google Cloud and Turso, Terraform | About 47 US dollars | A whole event in a local container. Not yet on real Google Cloud |
| **[Azure](./docs/site/operate/deploy-paths/page.mdx#azure-apps)** (Container Apps) | You can limit from which IP addresses organizers get in | Accounts at Azure and Turso, the Azure CLI | About 27 to 79 US dollars | A whole event in a local container. Not yet on real Azure |
| **[Sakura Cloud](./docs/site/operate/deploy-paths/page.mdx#sakura-server)** (server) | It runs at a provider in Japan | Accounts at Sakura Cloud and Turso, a domain | One server | A whole event in a local container. Not yet on real Sakura Cloud |
| **[Your own server](./docs/site/operate/deploy-paths/page.mdx#linux-server)** (Linux) | You can use a server that you have | A Linux server, a Turso account, a domain | One server | A whole event in a local container. Not yet on a real server |

Turso is a database service with a free plan to begin with. The costs are calculated from the list prices of December 2026.

For problems that use AWS, you also [connect an AWS account for each team](./DEPLOYMENT_GUIDE.md), in which the problem's environment is created. Problems that use Docker run only in events on your PC.

## Host on your PC

![Start Hello World on your PC](./docs/assets/readme/local.en.gif)

With [Homebrew](https://brew.sh), on macOS or Linux:

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud
```

Your browser opens the list of challenges signed in. Pick one and press **Play**. The terminal ends with these next steps and a link for the case that no browser opens. The link works once, within ten minutes. After that, use the organizer key.

If a port is in use, the terminal shows the command that starts TenkaCloud on another one.

[How to run the first event](https://tenkacloud.com/docs/getting-started/)

## Host in the cloud

![Review costs and open the organizer screen on simulated AWS](./docs/assets/readme/deploy.en.gif)

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud deploy aws
```

For Cloudflare, use `tenkacloud deploy cloudflare`. Nothing is created in the cloud until you answer `y`.

Back up the key file named on the first deployment.

The following cloud reset commands are unavailable in v3.3.0.

After redeploying, use your existing organizer key or company sign-in. If you lost the key, run the command printed last, usually `tenkacloud reset aws` or `tenkacloud reset cloudflare`. Confirming signs out all organizers of the selected organization and shows the new key only in your terminal. If AWS blocks the default region and allows just one alternative, deployment and reset both use that region.

[Update, delete, and the steps for the other places](./docs/site/operate/deploy-paths/page.mdx)

## Let an AI agent do it

Paste this into Claude Code or Codex. To host on your PC, say "run TenkaCloud on my PC" instead.

```text
Read https://github.com/susumutomita/TenkaCloud/blob/main/docs/agent-setup.md and deploy TenkaCloud to my AWS account.
```

## More

| You want to | Read |
| --- | --- |
| Host an event | [Run an event](./docs/site/operate/run-an-event/page.mdx) · [Choose the problems](./docs/site/operate/use-existing-pack/page.mdx) · [CTFd plugin](./integrations/ctfd/README.md) · [The single executable and the AWS Simulator](./docs/local-host.md) · [MCP server for AI agents](./docs/mcp.md) |
| Make your own problem | [Make your own](./docs/site/manual/problem-author/page.mdx) |
| Ask, or contribute | [Architecture](./docs/architecture/README.md) · [Contributing](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions) |

[Apache License 2.0](./LICENSE). TenkaCloud is an independent project and is not affiliated with, endorsed by or sponsored by Amazon Web Services, Inc.
