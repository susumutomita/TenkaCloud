# TenkaCloud host

The competition host is one executable. It carries the organizer and participant
interfaces and a problem catalog, and hosts on this machine with SQLite or, through
`tenkacloud cloud`, on Cloudflare Workers with a libSQL database such as Turso.
The same rules decide in both.

```bash
make tenkacloud
rust/target/release/tenkacloud help
```

`make local` builds the same host faster, without the Workers and with less optimization,
and keeps its state in `.tenkacloud` of the checkout.

On Linux `make tenkacloud` links the C library in, for which it needs `musl-gcc` (Debian and
Ubuntu: `sudo apt install musl-tools`). The result starts on any distribution of the same
processor. `make tenkacloud-package` packs it for others: with the licenses of everything that
it contains, and with a checksum.

## Releases

The workflow *Release the executable* builds it for Linux and macOS, on x64 and arm64, holds a
Battle on each and prepares a draft of the release with their checksums:

1. Push the tag of the release, such as `v3.0.0`.
2. Start the workflow on that tag, not on a branch. It takes the problems at one commit for all.
3. Read the draft, try an executable, and publish the draft. Until then nothing is public.

The macOS executables are not signed by an Apple developer account. macOS refuses to open such a
file if a browser downloaded it, until `xattr -d com.apple.quarantine tenkacloud` clears that.

## Crates

| Crate | Responsibility |
| --- | --- |
| `core` | Competition rules, HTTP contracts and their SQL; no network, driver, process or system clock |
| `cli` | The executable: listeners, exercise gateways, commands, embedded files |
| `sqlite`, `replica` | The database of the rules: a private file, or a copy of an organization's rows on libSQL |
| `worker`, `worker-bundle` | The service for many organizations on Workers, and the build of its files |
| `oidc` | Sign-in with an organization's identity provider; assertions of Cloudflare Access |
| `catalog`, `yaml`, `files` | Problem acquisition and validation, the reviewed Compose subset, private files |
| `docker`, `network` | Compose exercises, team networks, the Linux firewall guard and WireGuard ingress |
| `cloud`, `https` | CloudFormation exercises on the Simulator and AWS; outbound requests |
| `battle` | Coordination Battles in an embedded JavaScript engine without file, network or process access |
| `application` | Applications of the same machine as problems |

## Checks

`bun run test:rust` runs formatting, Clippy and every test. The tests use temporary
directories, loopback servers and stand-ins for Docker, `iptables`, WireGuard and AWS.

### Acceptance

`make tenkacloud-acceptance` holds a whole event on the built executable: it creates teams,
prepares environments, solves, scores, restarts, tears down and clears, in a temporary
directory. Without arguments it plays the Cryptography Battle and changes nothing else.

```bash
make tenkacloud-acceptance ARGS="--simulator /absolute/path/to/tenkacloud-simulator --docker"
```

`--simulator` adds Hello World, an application and a problem with a web page on that Simulator,
`--managed-simulator` lets the executable download one, and `--docker` starts real exercise
containers on this machine. If the downloaded Simulator has no `--aws-sdk-dir`, which the
application needs, it says so and leaves the application out.
`make tenkacloud-workers-acceptance` holds the event on the Workers instead, in Cloudflare's
local runtime (Linux x64). Neither of them uses AWS, Cloudflare or Turso accounts.

With `ARGS="--load 1800"`, either of them holds an event for 100 people at once instead, for 30
minutes. On the Workers, two more sizes follow. It fails if a request fails, a submission is lost
or the answers take too long.
[What was measured](../docs/architecture/rust-migration-ledger.md#負荷と費用の記録) is recorded.
