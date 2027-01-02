# Hosting on one computer: the details

[日本語](./local-host.ja.md)

[Start on your computer](./site/getting-started/page.mdx) shows how to start, stop, back up and let other devices join, and [Run an event](./site/operate/run-an-event/page.mdx) how to hold an event. This page has only what they leave out. `tenkacloud help` lists every option.

Your browser opens the organizer screen signed in, and the terminal ends with what to do next. If no browser opens, open the link there once within ten minutes. After that, use the organizer key. To open the link yourself, run `tenkacloud start --no-browser`.

## What `make local` needs

| Computer | Install |
| --- | --- |
| macOS | Git and Make (`xcode-select --install`), LLVM (`brew install llvm`), [Rust](https://rustup.rs) |
| Linux, or Windows with WSL2 | Git, Make and a C compiler (Debian and Ubuntu: `sudo apt install git build-essential`), [Rust](https://rustup.rs) |

Docker with Compose is needed only for Docker problems, and QEMU only for [problems with a server](#problems-with-a-server). On Linux `make tenkacloud` and `make deploy` also need `musl-gcc` (`sudo apt install musl-tools`).

## The single executable

`brew install susumutomita/tap/tenkacloud` installs the one of the newest [release](https://github.com/susumutomita/TenkaCloud/releases). `make tenkacloud` writes `rust/target/release/tenkacloud`, with the screens and the problems inside.

- **Where it runs:** on any Linux distribution, or on macOS, with the same processor as the computer that built it. Git and Rust are not needed there.
- **Its data:** `~/.local/share/tenkacloud`, on macOS `~/Library/Application Support/TenkaCloud`.
- **Its commands:** `tenkacloud start`, `down`, `reset` and `clear` do what `make local`, `make down`, `make local-reset` and `make local-clear` do.

## AWS exercises on the built-in Simulator

When only this computer takes part, AWS problems run on [TenkaCloudSimulator](https://github.com/susumutomita/TenkaCloudSimulator). The executable carries one release of it, so there is nothing to install or download. It never reaches AWS. With `--lan`, a VPN, a proxy or a public address there is no Simulator. `--no-simulator` leaves it out.

When a release carries both Simulators, `tenkacloud start --details` lists the choice for new events. The organizer's event page shows the saved choice. A problem runs on Rust only if its ID and the SHA-256 of its entire directory match the [verified list](../rust/crates/cli/verified-simulators.json). Other AWS problems and applications use Go. A release with Go alone keeps using Go.

Go keeps its state in `simulator/practice.db` and Rust in `simulator-rust/practice.db`. Keep both when updating. A saved event keeps its original Simulator even if the list changes. If that Simulator fails, restore it and restart the host. The host does not retry on the other one. Use `tenkacloud clear --plan` to review both databases before clearing local history. An explicit `--simulator-binary` selects one executable for the host. If saved events still need the bundled Rust Simulator, startup stops before launching the executable. Omit the override to resume those events or use a separate `--data` directory.

A problem can be chosen when TenkaCloudSimulator creates every resource of its template and gives participants every service that they need, such as Hello World. The organizer's **Problems** page lists the others with what is missing.

To use it, open **Cloud connections**, choose **Add connection** and **Add**, and then **Check**. This connects the simulated account `000000000000` with the role `TenkaCloud-SimulatorDeploy-Role`. TenkaCloud creates this role with only the rights that these problems need.

To see everything in the simulated account, open `/_simulator/console/` at the address that `tenkacloud start --details` shows as **AWS Simulator**, and sign in with the token of the file `simulator-token`. This token may do everything, so give it to nobody else.

TenkaCloudSimulator runs in a process of its own, which TenkaCloud starts and stops. For another version of it, start with `--simulator-binary <its executable>`. The directory `simulator` of the data directory has

- `practice.db`, the simulated account. It stays when you stop TenkaCloud. Before another release of TenkaCloudSimulator opens it for the first time, TenkaCloud copies it to `practice.db.<release>.bak`.
- `simulator-token`, the token.
- `bin`, the unpacked TenkaCloudSimulator (about 115 MB). It is checked at every start and unpacked again if it was changed.

**From TenkaCloud 3.0.0:** that release had another, smaller Simulator, which kept its account in `account.db`. Environments that you prepared with it are not in `practice.db`, so they show as failed after the update. Tear that event down and prepare it again. If it had already started, tear it down and create a new event.

What participants get depends on the problem:

- **Credentials for the AWS CLI.** They have the rights of the problem's viewer role. The copied setup defines an `aws` function that adds `--endpoint-url`. It was tested with AWS CLI v1 1.46.3, boto3 1.43.62 and AWS SDK for JavaScript 3.1161.0. Older SDKs may ignore `AWS_ENDPOINT_URL`. The commands have to run on this computer.
- **Open AWS Console.** On the page **SSO Credentials**, like the credentials above. It opens the console of TenkaCloudSimulator with the rights of the viewer role: at the team's own SSM parameter, or, for [problems with a server](#problems-with-a-server), for a shell on its instance in **Session Manager**. It is not the console of Amazon.
- **A web page.** It shows the page on the team's own API Gateway.
- **A shell on a server**, for [problems with a server](#problems-with-a-server). Participants open it as on AWS: in the console, under **EC2**, select the instance and press **Connect with Session Manager**. It has the rights of the viewer role. TenkaCloudSimulator allows one shell per instance at a time. `aws ssm start-session` does not work with it. The console of the [smaller Simulator](#with-the-smaller-simulator) opens no server, so there the page of the problem has a terminal.

`tenkacloud simulator` starts TenkaCloudSimulator alone, for the AWS CLI and SDKs of this computer, and takes all of its options. A problem that works on the Simulator can still fail on AWS.

### Problems with a server

Some problems, such as Hello World Battle, give each team a virtual machine. It runs Amazon Linux in QEMU on this computer (Linux, macOS or WSL2, with an Intel, AMD or ARM processor). There are two ways. TenkaCloudSimulator can do more, and a disk for the smaller Simulator is easier to make.

A machine needs three to four minutes to start, and 1 to 1.5 GB of memory. It reaches neither this computer nor other devices nor the Internet. That does not protect against an attack on QEMU itself: without hardware virtualization, which is not used here, [its developers promise no safety](https://www.qemu.org/docs/master/system/security.html). **Hold such an event only with people whom you would let use this computer.**

Participants press **Start scoring** on the page of the problem. This registers `http://<Ec2HostHint>` and `http://<Ec2HostHint>:8080`. The name exists only in the Simulator.

#### With TenkaCloudSimulator

It takes its machines from a bundle: QEMU, a disk with Amazon Linux, and what the problems install. Its releases do not contain one, so build it once. This needs Python 3, Go and 6 GB of free space, and takes about 10 minutes:

```sh
sudo apt install qemu-system-x86 qemu-utils genisoimage   # macOS: brew install qemu
git clone --branch v0.3.7 https://github.com/susumutomita/TenkaCloudSimulator ../TenkaCloudSimulator
data="$PWD/.tenkacloud/host"                              # the single executable: "host" in its data directory
mkdir -p -m 700 "$data"
cd ../TenkaCloudSimulator
PATH="$(GOTOOLCHAIN=go1.26.11 go env GOROOT)/bin:$PATH" python3 test/battle/image/build_bundle.py --out "$data/battle-bundle"
```

The next start finds the bundle in the data directory, and these problems can be chosen. `--battle-bundle <directory>` names another place.

- Every start checks the bundle and unpacks it below `/tmp` (about 2 GB, and as much again for each machine), also for an event without these problems. TenkaCloud deletes that when it stops, or says where it is. To avoid this, move the bundle out of the data directory.
- **Tear down these environments before you stop TenkaCloud.** Their machines end with it, and TenkaCloudSimulator cannot start or delete them afterwards: they stay in the list, give no points, and their teardown fails. Create a new event then.
- The machines work for 23 hours after a start.

#### With the smaller Simulator

```sh
sudo apt install qemu-system-x86   # macOS: brew install qemu
TENKACLOUD_HOME=.tenkacloud rust/target/local/tenkacloud simulator prepare   # the single executable: tenkacloud simulator prepare
make local LOCAL_ARGS="--machine-disk $PWD/.tenkacloud/host/machine-disk.qcow2"
```

The second command downloads the image that Amazon publishes (1.8 GB), checks it, and writes `machine-disk.qcow2` into the data directory. That takes 15 minutes or longer. What a machine changes on its disk stays until the environment is torn down.

With `--machine-disk` a smaller Simulator inside the executable runs instead of TenkaCloudSimulator, with an account of its own in `account.db`. It has IAM roles, STS, CloudFormation, the Parameter Store and Run Command of SSM, Lambda functions in Python, web pages on API Gateway, and EC2 instances in a VPC.

### Another Simulator

To use another AWS Simulator that already runs on this computer, name its address and a private file with its operator token:

```sh
make local LOCAL_ARGS="--simulator-endpoint http://127.0.0.1:4566 --simulator-token-file /absolute/path/to/simulator-token --simulator-region ap-northeast-1 --simulator-bootstrap"
```

- Give `--simulator-endpoint`, `--simulator-token-file` and `--simulator-region` together.
- The address is a loopback IP address with a port.
- Only the user who starts TenkaCloud may read the token file (mode `0600`).
- `HTTPS_PROXY`, `AWS_REGION` and `AWS_ENDPOINT_URL` change nothing here.
- `--simulator-bootstrap` creates the deployment role. It never overwrites a stack or role that something else created.
- The same problems can be chosen as on the one that TenkaCloud starts. Problems with a server need a TenkaCloudSimulator that runs with `--battle-runtime-config`.

## An application of your own as a problem

`make local LOCAL_ARGS="--application <directory>"` turns an application on this computer into a problem. See [Write a problem](./site/manual/problem-author/page.mdx).

## Invitation links

A link that you copy from the organizer console has the form `<participant-URL>/login#invite=<team-key>`. It contains the team key, so send it only to that team, and keep it out of logs and screenshots.

## Set up with Claude Code

Run `claude` in the cloned repository and type `/tenkacloud-setup`. It checks your tools and ports, asks how you will host, builds TenkaCloud and gives you the `make local` command to run in your own terminal.

## Terraform exercises

The Terraform commands are experimental and not connected to events or points. See [Terraform exercises](./terraform-exercises.md).
