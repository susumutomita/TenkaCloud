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

**Invited to an event?** You only need the URL and the team key from your organizer.

## Quickstart

With [Homebrew](https://brew.sh), on macOS or Linux:

```bash
brew install susumutomita/tap/tenkacloud
tenkacloud
```

Your browser opens the organizer screen signed in. If it stays closed, open the private Organizer link in the terminal once within ten minutes. After that, use the organizer key. To open the link yourself, run `tenkacloud start --no-browser`.

If it says `Cannot listen on 127.0.0.1:5175`, another program uses that port: start it with `tenkacloud start --participant-port 5176`.

No AWS account is needed. [How to run the first event, and how to build it from the source](https://tenkacloud.com/docs/getting-started/)

## Host in the cloud

Install what `make local` needs and the [command of Turso](https://docs.turso.tech/cli/installation), and sign in with the AWS CLI. On macOS start Docker too; on Linux install `musl-tools`. Then:

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make deploy
```

The first time you sign in to Turso in the browser. It shows the AWS account and what it creates, asks once, and prints the two addresses and the organizer key. After you change problems or this checkout, `make deploy` again brings them there. `make destroy` deletes the service. With `make deploy TO=cloudflare` the same service runs on Cloudflare Workers, with its data in Cloudflare's own database D1. It then needs no Turso and is made to fit the [free plan](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan).

After redeploying, use your existing organizer key or company sign-in. If you lost the key, run the command printed last, usually `tenkacloud reset aws` or `tenkacloud reset cloudflare`. Confirming signs out all organizers of the selected organization and shows the new key only in your terminal. If AWS blocks the default region and allows just one alternative, deployment and reset both use that region.

- **Back up the key file** that the first deployment names.
- This is a **preview**. It has been set up and deleted in a real AWS account with Turso, and a small event of one team ran there. Cloudflare has not been tried.
- The cloud services charge you for what you use.

[Deployment guide](./DEPLOYMENT_GUIDE.md): AWS problems, sign-in, other clouds, backups and removal

## More

- [Run an event](./docs/site/operate/run-an-event/page.mdx) · [Choose the problems](./docs/site/operate/use-existing-pack/page.mdx) · [Make your own](./docs/site/manual/problem-author/page.mdx)
- [The single executable and the AWS Simulator](./docs/local-host.md) · [MCP server for AI agents](./docs/mcp.md) · [CTFd plugin](./integrations/ctfd/README.md)
- [Architecture](./docs/architecture/README.md) · [Contributing](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions)

[Apache License 2.0](./LICENSE). TenkaCloud is an independent project and is not affiliated with, endorsed by or sponsored by Amazon Web Services, Inc.
