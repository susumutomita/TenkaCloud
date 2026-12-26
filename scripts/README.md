# Repository scripts

| Directory or command | Purpose |
| --- | --- |
| `lib/` | Helpers shared between scripts |
| `cloudscape/` | Takes the styles and icons that the interfaces name from the npm package of Cloudscape |
| `release/` | The downloads of Keep It Cold |
| `quality/`, `security/`, `tests/` | Quality gates, dependency audit and checks of the commands |
| `docs/` | Checks the [manuals](../docs/site) |
| `landing/` | Puts the web version of Keep It Cold together for the web site |
| `ops/` | The help text of `make` |

From the repository root, `make local` builds and starts the competition host. The host itself,
its interfaces and what builds them are the Rust workspace in [`rust/`](../rust/README.md).
`make down` stops the owned local process and Docker runtimes, preserving event
and Docker data. Pass options with `LOCAL_ARGS`; a custom data directory must
match between start and down. New on-demand Docker jobs remain stopped until a
participant resumes them; writable layers and volumes survive, not RAM. There is
no automatic eviction or reset. Do not remove its database or keys to reset it.

New Docker events prepare up to 512 dormant jobs. Defaults allow 3 active
environments per team, 12 across the host and 4096 MiB of summed configured
container-memory caps. Override with `--max-active-per-team`,
`--max-active-environments` and `--container-memory-mib` through `LOCAL_ARGS`.
The 40 gateway slots are active-only; runtime-port assignments survive Stop.
The synthetic 100-job test checks runtime-port demand below 300 for the selected
catalog. It provides allocation evidence; Docker capacity needs a separate benchmark.
Existing events retain their legacy lifecycle.

`tenkacloud cloud` deploys and manages the shared service; see the
[deployment guide](../DEPLOYMENT_GUIDE.md#cloud-hosting). AWS problem-template authoring
commands do not deploy the competition platform.

Problem authors use `tenkacloud pack init` and `tenkacloud pack validate`. The generic catalog/workbench exposes 26 current definitions (17 Compose problems) and one terminal
declarations. Representative real Docker/browser checks on earlier snapshots covered SQL and PostgreSQL
terminal checkpoints, team separation and preserved work after restart; they do
not prove complete play-throughs of every problem. AWS-service problems run on
the TenkaCloud Simulator locally, and in real AWS accounts only on the shared service.
