# TenkaCloud host

The competition host is one executable. It carries the organizer and participant
interfaces and a problem catalog, and hosts on this machine with SQLite or, through
`tenkacloud cloud`, on Cloudflare Workers, on AWS Lambda or as a process in any other cloud, with its data in a
libSQL database such as Turso or, on Workers, in Cloudflare's D1.
The same rules decide in both.

```bash
make tenkacloud
rust/target/release/tenkacloud help
```

`make local` builds the same host faster, without the Workers and with less optimization,
and keeps its state in `.tenkacloud` of the checkout.

Both put a release of [TenkaCloudSimulator](https://github.com/susumutomita/TenkaCloudSimulator) into the
executable, for AWS problems. [`simulator.json`](../simulator.json) names it with the digest of its
executable for each platform; the build downloads the one for this machine once and compares it. To
move to its newest release, run `make simulator-update`, then `make tenkacloud` and
`make tenkacloud-acceptance ARGS="--simulator"`, and put the changed file into a pull request.

On Linux `make tenkacloud` links the C library in, for which it needs `musl-gcc` (Debian and
Ubuntu: `sudo apt install musl-tools`). The result starts on any distribution of the same
processor. `make tenkacloud-package` packs it for others: with the licenses of everything that
it contains, and with a checksum.

## Releases

Start the workflow [*Release the executable*](https://github.com/susumutomita/TenkaCloud/actions/workflows/release-executable.yml)
on `main` with the version, such as `v3.0.0`. It takes the newest commit of `main` and

1. runs every check of a pull request on it,
2. builds the executable for Linux and macOS, on x64 and arm64, with the problems at one commit for all,
3. holds a Battle on each, and on Linux every other [acceptance](#acceptance) run as well,
   builds one Linux x64 image from the tested executable with the [Dockerfile](crates/cli/src/cloud/templates/Dockerfile),
   plays another Battle on that image and writes [the page that holds an event](#an-event-inside-a-web-page) with the same problems,
4. waits until the owner of the repository [approves the release](#the-approval),
5. checks the version on `ghcr.io/susumutomita/tenkacloud` before tagging the commit, sends the
   tested image if missing and publishes the executables, the page and their checksums,
6. pulls the version without signing in and compares its digest in a separate job called `anonymous`.

Then [bring the release to Homebrew](#homebrew).

If something fails before step 5, there is no tag and no release. When GitHub has no Mac free,
it cancels that job after 15 minutes. Then, or if step 5 itself fails, run the failed jobs of that
run again: it goes on with what is built, and keeps a tag that it made.

Pull requests do not build the executable. When a change may break what only this workflow
tries, such as the built pages, the static linking or an event on Workers or AWS Lambda, start it on the branch
with *publish* turned off. Then it stops after the third step. The image stays in the run's artifacts.
Compare its digest in the run summary with the one in the publish step on a release. If the version
already exists, only the same digest can proceed. A mismatch or a failed lookup stops the run before tagging. Keep the old image
and investigate before choosing another version. There is no `latest` tag.

The macOS executables are not signed by an Apple developer account. macOS refuses to open such a
file if a browser downloaded it, until `xattr -d com.apple.quarantine tenkacloud` clears that.
Homebrew does not mark what a formula installs, so it starts at once.

### First image release

GitHub starts a new package as private. The first anonymous pull will then fail. The executables
are already public. Only the repository owner should make the package public, after checking
the version, source and digest in the run summary.
On GitHub, open the owner's *Packages*, choose *tenkacloud*, open *Package settings*, then
*Danger Zone* and *Change visibility*. Choose *Public* and confirm only after checking the package.
[This cannot be undone](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility).
Re-run just the `anonymous` job in the same run. Do the same after a temporary registry outage
during this check. It needs no approval or credentials and publishes nothing.
For example, after releasing `v3.0.0`, on a machine signed out of GHCR,
run `docker pull --platform linux/amd64 ghcr.io/susumutomita/tenkacloud:v3.0.0` and compare the
printed digest with the summary. Use the actual release version.

### The approval

Anyone who may write to the repository, a program included, can start the workflow. It publishes only after the
owner has opened the run, compared version and commit, and pressed *Review deployments*, *release*,
*Approve and deploy*. GitHub waits 30 days for that. *Reject* ends the run without a tag.

This needs one setting: in *Settings*, *Environments*, the environment `release` has the owner as its only
*required reviewer*. *Prevent self-review* stays off, because the owner starts the run as well. Without that
setting, the workflow refuses to publish.

Only the existing publish job can write packages in this workflow. It uses the run's `GITHUB_TOKEN`.
There is no separate image approval or registry key. The approval guards this workflow alone.
Anyone with the corresponding permissions can still make a tag, publish a release or push an image
outside it. A program signed in as the owner with full access, such as `gh` on the owner's computer,
can approve a run.

### Homebrew

`brew upgrade` finds a release once the [formula](https://github.com/susumutomita/homebrew-tap/blob/main/Formula/tenkacloud.rb)
names it. After the release is published, run this in a checkout of
[`homebrew-tap`](https://github.com/susumutomita/homebrew-tap), with the version of the release:

```bash
scripts/update-tenkacloud v3.0.0
```

Put the change into a pull request there. It may change only the version and the checksums, for each of the
four executables. The checks of that pull request install and start each of them. A maintainer merges it.

The release workflow does not do this itself: it would need a key that can write to the other repository, and
whoever got hold of that key could change what `brew install` runs on other people's computers.

### Update notices

When a released executable starts locally, it checks for a newer stable version in the background.
Homebrew installations check the official tap; direct downloads check GitHub Releases for a binary
for this platform. The notice appears in the terminal and in the signed-in organizer console, not
for participants. The check itself never installs anything or restarts a host.

For Homebrew, a private file in the host data directory keeps the last tap result.
Only on a later interactive start, when the same official installation is still in use and every
event has ended, entered teardown or been archived, can you choose to run
`brew update && brew upgrade susumutomita/tap/tenkacloud`. Answering
`yes` runs those commands and starts the verified executable with the original arguments if its version is at least the one offered.
Any other answer except `y` or `はい` leaves the installation alone. CI and unattended launches
do not ask. If an upgrade fails, the running executable continues startup. Homebrew may already
have changed its own files or links. This is not a rollback of Homebrew.

An unreachable source does not hold up startup. To disable the public version lookup and the prompt, set
`TENKACLOUD_NO_UPDATE_CHECK=1` when starting the host.

## Crates

| Crate | Responsibility |
| --- | --- |
| `core` | Competition rules, HTTP contracts and their SQL; no network, driver, process or system clock |
| `cli` | The executable: listeners, exercise gateways, commands, embedded files |
| `sqlite`, `replica` | The database of the rules: a private file, or a copy of an organization's rows on libSQL or D1 |
| `worker` | The service for many organizations on Workers |
| `browser` | The whole host inside a web page: the service for both screens, its database and the Simulator, with nothing behind it |
| `console`, `portal` | What organizers and participants see, in their browser |
| `ui` | The parts, languages and sign-in of the interfaces, with the styles and icons of Cloudscape |
| `build` | What `make` runs to select problems, to build the interfaces and the service into WebAssembly, JavaScript and pages, and to pack a release |
| `oidc` | Sign-in with an organization's identity provider; assertions of Cloudflare Access |
| `catalog`, `yaml`, `files` | Problem acquisition and validation, the reviewed Compose subset, private files |
| `docker`, `network` | Compose exercises, team networks, the Linux firewall guard and WireGuard ingress |
| `cloud`, `https` | CloudFormation exercises on the Simulator and AWS; outbound requests |
| `simulator` | A smaller Simulator than TenkaCloudSimulator, without network, file or clock of its own. The host uses it only with `--machine-disk`, and `browser` in a web page |
| `guest` | The virtual machines of that smaller Simulator: QEMU, a network that ends in this process, commands and terminals |
| `python` | CPython for the simulated functions, interpreted without file, network or process access |
| `battle` | Coordination Battles in an embedded JavaScript engine without file, network or process access |
| `application` | Applications of the same machine as problems |

### The look of the interfaces

They look as Cloudscape, the design system of the AWS console, has its parts. The screens name
its classes and icons as Rust constants, such as `cs::button::VARIANT_PRIMARY` and
`svg::REFRESH`. `cargo run -p tenkacloud-build -- cloudscape` takes exactly those from the npm
package and writes `ui/src/cloudscape.rs` and the two style sheets in `ui/web`; run it after naming
another one. A test compares what is committed. `ui/web/base.css` and the sheets of `console` and `portal` only
say how the parts stand to each other.

### An event inside a web page

`make page` writes a directory that any static web server can offer, below any address. Whoever
opens its `index.html` holds an event in their own browser. Nothing answers behind it, so one visitor or a
million cost the operator the same: the files. It first builds what `make local` builds.

```bash
make page OUTPUT=.cache/page PROBLEMS=hello-world,crypto-battle
```

Every release has it as `tenkacloud-<version>-page.tar.gz`, for a website that offers it without building it.
The licenses of what it is built from are in it.

- `worker.js` runs `crates/browser` on a thread of the page: the service of `crates/worker`, SQLite in
  memory and the Simulator. A visitor downloads less than 6 MB, compressed.
- `organizer/` and `participant/` are the same screens that the executable has, in frames.
  `screen.js` runs before each of them and carries its requests to the page around it.
- `cloud.js` shows the console of the Simulator in a third frame.
- `players.js` prepares an event with one team and all problems of the page through the same API as the
  screens. The visitor plays alone. The page never submits answers on behalf of computer teams.
- `page.js` opens the participants' list of problems as soon as the host is ready. A link such
  as `/play/?play=hello-world&lang=en` opens that problem directly. Use `play=crypto-battle` for
  the Battle, or `lang=ja` for Japanese. An unavailable problem opens the list and explains that
  the requested problem is not on the page; all the included problems still share one event.
  The second tab shows the organizers' screen. Copy an invitation there and choose **Join as this team** on the same
  page. The event exists only in that tab of the browser.
- The bar above the screens follows the language selected in either screen. **Home page** returns to
  tenkacloud.com in that language, including while the host loads or if it fails to start.

The page offers problems that need neither Docker nor a virtual machine nor a function: the Simulator there
has parameters and roles, and leaves out Python, which is larger than all the rest. All problems share
one event, which allows at most one coordination Battle. By default `make page` keeps the first playable
one and reports why it omitted the others. To choose a different one, list the problems you want in
`PROBLEMS`. Naming two coordination Battles fails the build.

The answers are in the visitor's browser too, so use this page only to try TenkaCloud.
A Content Security Policy around it has to allow scripts, workers and frames of the same site,
`wasm-unsafe-eval`, inline styles, and fonts and images from `data:`.

## Checks

`make test` runs formatting, Clippy and every test. The tests use temporary
directories, loopback servers and stand-ins for Docker, `iptables`, WireGuard and AWS.

### Acceptance

`make tenkacloud-acceptance` holds a whole event on the built executable: it creates teams,
prepares environments, solves, scores, restarts, tears down and clears, in a temporary
directory. It plays the made-up problems of [`fixtures/samples`](./fixtures/samples), whichever ones the
executable was built with. Without arguments it plays their Battle and changes nothing else.

```bash
make tenkacloud-acceptance ARGS="--simulator --docker"
```

`--simulator` adds a problem with a parameter, an application and two problems with functions on
the TenkaCloudSimulator that the executable carries, and `--docker` starts real exercise containers on this machine.
`make tenkacloud-workers-acceptance` holds the event on the Workers instead, in Cloudflare's
local runtime (Linux x64), first with a libSQL server and then with the D1 of that runtime, and `make tenkacloud-service-acceptance` on `tenkacloud cloud serve`, as a
container platform runs it. With `ARGS=--lambda` the latter has the executable deploy itself as a
function, into a stand-in for an AWS account that unpacks what it gets, reads the template and starts
as many processes as AWS Lambda would. None of them uses AWS, Cloudflare or Turso accounts.

With `ARGS="--load 1800"`, any of them holds an event for 100 people at once instead, for 30
minutes. On the shared service, two more sizes follow. It fails if a request fails, a submission is lost
or the answers take too long.

#### What was measured

In December 2026, on one Linux container with 4 cores that also produced the load, three runs of 30
minutes each. A person refreshed the screens as the portal does, and all teams answered in the same
moment. No request failed and no accepted answer was lost. Milliseconds are the median and the 95th
percentile, the highest of the three runs.

| 100 people | Reading | Answering | Processor time | Memory |
| --- | --- | --- | --- | --- |
| Local host | 20 / 317 | 501 / 610 | 802 s | 76 MB |
| Workers in Cloudflare's local runtime, 20 ms to the database | 39 / 94 | 387 / 680 | 410 s | Not limited there |

In each run the Workers answered about 55,000 requests, read up to 420,000 rows, wrote up to 7,900 and
exchanged up to 409 MB with the database. A second organization of 50 people did not slow down the first one. Answers to one Battle
wait for each other, so they take longer the more processes write at once. Real Workers, a hosted database and a
real bill have not been measured.

With D1 in the same runtime and 20 ms to it, 100 people played for one minute. Reading took 28 / 49 and
answering 129 / 153 milliseconds. The 1,940 requests read 10,700 rows and wrote 550, and no request failed.

This is the processor time of one request with D1 and 20 teams, in milliseconds, with nothing else going on:

| Request | Median | Highest |
| --- | --- | --- |
| Reading in the portal or the console | 1.3 to 2.8 | 8 |
| Answering in a Battle | 3.6 | 6 |
| Creating the event | 10 to 25 | |
| Asking for its preparation | 11 to 16 | |
| Preparing it afterwards | 53 to 69 | |
| The first request after a pause | 69 to 86 | 91 |
| The schedule, with nothing to do | 1.2 | 5 |
| What the Worker needs of that, before the object | 0.6 | 2.6 |

#### On a deployed service

The same event can be held on a service that `tenkacloud cloud deploy` put into real accounts. The
test gets the two addresses and the organizer keys of two organizations, and no cloud credentials.
It tears down every event that it began, also when it fails.

1. Deploy the service with `--catalog rust/fixtures/samples.json` and without `--require-identity`, and create two organizations for the test, for example `rehearsal` and
   `neighbor`, with `tenkacloud cloud create`. Cloudflare may need some minutes until it fires the
   schedule of a new service.
2. Put their organizer keys into `TENKACLOUD_ORGANIZER_KEY` and `TENKACLOUD_NEIGHBOR_KEY`.
3. Run it with the addresses that the deployment printed:

```bash
make tenkacloud-acceptance ARGS="--service https://my-service-admin.example.workers.dev https://my-service-participant.example.workers.dev"
```

`--aws-account 123456789012` adds the problem with a parameter in that AWS account, which the console of the first
organization must list already. It creates a stack there and removes it. `--load 300` measures 100
people for five minutes instead; the answers then include the way from this machine to the service,
and the requests count toward the bill. Remove the two organizations with
`tenkacloud cloud delete`.
