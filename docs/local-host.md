# Hosting on one machine: the details

[日本語](./local-host.ja.md)

The [README](../README.md#quickstart) starts a first event. [Getting started](./site/getting-started/page.mdx) covers other devices, Tailscale, stopping and resuming, and the [organizer manual](./site/manual/organizer/page.mdx) covers running an event. This page holds what they leave out. `tenkacloud help` lists every option.

## The single executable

`make tenkacloud` writes `rust/target/release/tenkacloud`, with the screens and the problems inside.

- **To build it:** on Linux `musl-gcc` (Debian and Ubuntu: `sudo apt install musl-tools`), on macOS LLVM (`brew install llvm`).
- **To run it:** any Linux distribution, or macOS, with the same processor as the computer that built it. Git, Bun, Node and Rust are not needed, and Docker only for Docker exercises.
- **Its data:** `~/.local/share/tenkacloud`, on macOS `~/Library/Application Support/TenkaCloud`.
- **Its commands:** `tenkacloud down`, `reset` and `clear` do what `make down`, `make local-reset` and `make local-clear` do.

## AWS exercises on the built-in Simulator

Same-machine loopback hosting offers AWS exercises on an AWS Simulator. It is part of the host's own executable, so nothing is downloaded or started for it, and it never reaches AWS. It has IAM roles, STS, CloudFormation, the SSM Parameter Store and Run Command, Python functions on Lambda, web pages on API Gateway, and EC2 instances in a VPC. That is what the four AWS problems need that TenkaCloud offers there: Hello World, the Lambda Settings Viewer (`lambda-settings-viewer`), kintone Classics (`kintone-aruaru`) and Hello World Battle (`hello-world-battle`). Other AWS problems stay hidden. The host keeps the simulated account and its private key in `simulator` in its data directory, and a restart continues with them. LAN, public, proxy and VPN hosting have no Simulator. `make local LOCAL_ARGS="--no-simulator"` leaves it out here as well.

`tenkacloud simulator` starts the same Simulator alone, for the AWS CLI and SDKs of this machine.

The host creates a deployment role with the least rights that these problems need, and trusts only its own ExternalId. In the organizer account setup, register the account `000000000000` with the role `TenkaCloud-SimulatorDeploy-Role`, then verify it. Event creation, deployment, team login, grading and teardown are the same as with AWS. Saved AWS jobs of problems that are not offered here are refused before any request, and keep their state.

What participants get depends on the problem:

- **CLI credentials.** The panel shows temporary keys of the problem's viewer role and the Simulator's address. The copied setup defines an `aws` function for this shell that passes `--endpoint-url`, and adds the loopback host to `NO_PROXY`. It was tested with AWS CLI v1 1.46.3, boto3 1.43.62 and AWS SDK for JavaScript 3.1161.0. Older SDKs may ignore `AWS_ENDPOINT_URL`. Commands must run on the host's machine.
- **Open Simulator Console** shows the team's own SSM parameter in the browser, for a problem that has one, after a sign-in with a one-use code. It is not the AWS console.
- **A web page.** The host relays the page of the team's own API Gateway stage on an exercise port, and nothing else of the Simulator.
- **A terminal** in the portal, for a problem with a server. It opens a shell on the team's own instance, with the rights of the viewer role.

### Hello World Battle

Hello World Battle has a virtual machine per team. It runs Amazon Linux in QEMU on the host's machine (Linux or macOS, amd64 or arm64; WSL2 on Windows). Prepare that once:

```sh
sudo apt install qemu-system-x86   # macOS: brew install qemu
TENKACLOUD_HOME=.tenkacloud rust/target/local/tenkacloud simulator prepare   # a release: tenkacloud simulator prepare
```

The second command downloads the image that Amazon publishes (1.8 GB), checks it, starts it once to add an agent and the packages that problems install, and writes `machine-disk.qcow2` into the data directory. That takes a quarter of an hour or longer. From then on, a start offers the Battle. `--machine-disk <file>` names the disk if it is somewhere else. QEMU imitates the processor, so a machine needs about three minutes to start. It uses about 1 GB of memory (up to 1.4 GB), and keeps what it changes on its disk in the data directory until the environment is torn down.

A machine has a network of its own that ends in the host's process: it reaches neither this computer nor other machines nor the Internet. That is no protection against an attack on QEMU itself: [its developers promise none](https://www.qemu.org/docs/master/system/security.html) without hardware virtualization, which is not used here. Hold the Battle only with people whom you would let use this computer. Participants register `http://<Ec2HostHint>` and `http://<Ec2HostHint>:8080` as the problem asks. This name exists only in the Simulator, so the host asks the machine itself whether the page answers. Disruptions run as `TenkaCloud-SimulatorCommand-Role`, which can only send `AWS-RunShellScript` to instances of the Battle.

### Another Simulator

To use another AWS Simulator that already runs on this machine, name its address and the private file with its operator token:

```sh
make local LOCAL_ARGS="--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /absolute/path/to/simulator-token --simulator-region ap-northeast-1 --simulator-bootstrap"
```

The three `--simulator-…` options belong together. The address is a literal loopback address with a port. The token file belongs to the host's user and is readable by nobody else (mode `0600`). Requests never use a proxy, whatever `HTTPS_PROXY` says, and `AWS_REGION` or `AWS_ENDPOINT_URL` alone change nothing. `--simulator-bootstrap` creates the deployment role. It never overwrites a stack or role that this installation did not create. The host cannot reach the virtual machines of such a Simulator, so it does not offer Hello World Battle there.

A successful rehearsal on the Simulator does not prove that a problem works on AWS.

## An application of your own as a problem

`make local LOCAL_ARGS="--application /absolute/path/to/application"` starts an application of this machine with its own command (the `local` target of its Makefile, or the `local` script of its `package.json`) and connects it to an event. TenkaCloud reads its CDK output, shows the progress of all of its stacks without a limit on their number, and judges answers against its simulated AWS account. The application's files are not changed. The first start writes a draft problem into the data directory; you write the question, the points and the checks. Import only an application that you trust, because it runs with your rights. This is for same-machine hosting. See the [problem author manual](./site/manual/problem-author/page.mdx).

## Invitation links

A team invitation copied from the organizer console has the form `<participant-URL>/login#invite=<team-key>`. Treat the link as a secret: send it only to its intended recipient and keep it out of public logs and screenshots.

## Set up with Claude Code

Run `claude` in the cloned repository and type `/tenkacloud-setup`. It checks your tools and ports, asks how you will host, runs `make install` and builds the `make local` command for you to run in your own terminal.

## Terraform exercises

The Terraform commands for organizers are experimental and not connected to hosting or scoring. See [Terraform exercises](./terraform-exercises.md) (Japanese).
