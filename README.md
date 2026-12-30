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

<a href="https://www.producthunt.com/products/tenkacloud?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-tenkacloud" target="_blank" rel="noopener noreferrer"><img alt="TenkaCloud - Open-source cloud competitions on real AWS accounts | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1209524&amp;theme=light&amp;t=1785406694086"></a>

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

This puts TenkaCloud into your own AWS account. Its data goes into a database of [Turso](https://turso.tech). You can also put it on Cloudflare.

### 1. Install what you need

Both macOS and Linux need [Homebrew](https://brew.sh), the `brew` command below. If you do not have it, install it first, and run the commands it shows at the end.

On macOS, run this. At the end Docker opens: follow it until Docker runs.

```bash
brew install llvm awscli tursodatabase/tap/turso
brew install --cask docker-desktop
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
open -a Docker
```

On Linux (Debian, Ubuntu), run this. You do not need Docker.

```bash
sudo apt install git build-essential clang musl-tools
brew install awscli tursodatabase/tap/turso
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

The line with `curl` installs [Rust](https://rustup.rs), which builds TenkaCloud. Answer its question with Enter.

### 2. Sign in to AWS

Sign in with the AWS CLI to the AWS account that will host TenkaCloud. Use an account that holds nothing else.

```bash
aws login
```

### 3. Deploy

```bash
git clone https://github.com/susumutomita/TenkaCloud.git
cd TenkaCloud
make deploy
```

1. It builds TenkaCloud. The first time this can take more than ten minutes.
2. The first time, a browser opens. Sign in to Turso there, or sign up.
3. It shows the AWS account, what it creates and what that costs. Answer `y` to go on. Until then it creates nothing in AWS.
4. It prints the address for organizers, the address for participants and the organizer key. Open the address for organizers and sign in with that key.

Next: [run an event](./docs/site/operate/run-an-event/page.mdx)

- **Back up the key file** that the first deployment names.
- This is a **preview**. It has been set up and deleted in a real AWS account with Turso, and a small event of one team ran there. Cloudflare has not been tried.
- The cloud services charge you for what you use.

### Update and delete

Run these in the directory `TenkaCloud`.

| You want | Command |
| --- | --- |
| The latest problems | `make deploy` |
| A newer TenkaCloud | `git pull`, then `make deploy`. Data and addresses stay |
| To delete the service | `make destroy`. The database and the key file stay |

### On Cloudflare

With `make deploy TO=cloudflare` the same service runs on Cloudflare Workers, with its data in Cloudflare's own database D1. It then needs no Turso and is made to fit the [free plan](./DEPLOYMENT_GUIDE.md#on-cloudflares-free-plan). You need an API token of Cloudflare first: [how to put it on Cloudflare](./docs/site/operate/deploy-paths/page.mdx#cloudflare-workers)

[Deployment guide](./DEPLOYMENT_GUIDE.md): AWS problems, sign-in, other clouds, backups and removal

## More

- [Run an event](./docs/site/operate/run-an-event/page.mdx) · [Choose the problems](./docs/site/operate/use-existing-pack/page.mdx) · [Make your own](./docs/site/manual/problem-author/page.mdx)
- [The single executable and the AWS Simulator](./docs/local-host.md) · [MCP server for AI agents](./docs/mcp.md) · [CTFd plugin](./integrations/ctfd/README.md)
- [Architecture](./docs/architecture/README.md) · [Contributing](./CONTRIBUTING.md) · [Discussions](https://github.com/susumutomita/TenkaCloud/discussions)

[Apache License 2.0](./LICENSE). TenkaCloud is an independent project and is not affiliated with, endorsed by or sponsored by Amazon Web Services, Inc.
