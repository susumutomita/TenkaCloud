# Repository scripts

| Directory or command | Purpose |
| --- | --- |
| `host-build/` | Builds the organizer and participant interfaces that the [host executable](../rust/README.md) carries |
| `cloud-hosting/` | Current cloud deployment, standard CDK bootstrap, coordinated teardown and ownership checks |
| `lib/` | Helpers shared between scripts and the cloud hosting |
| `problem-pack/` | Authoring, validation and immutable local snapshots; installation is not event integration |
| `release/` | Unpublished candidate identity checks; no publication command |
| `quality/`, `workspace/`, `security/` | Quality gates, workspace checks and dependency audit |
| `landing/` | Documentation and landing page generation |
| `deploy-battles.sh`, `destroy-battles.sh`, `delete-battles.sh` | Explicit AWS problem-template author tools; never an implicit startup action |

From the repository root, `make local` builds and starts the competition host. The host itself
is the Rust workspace in [`rust/`](../rust/README.md).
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

`make deploy` and `make destroy` use the current cloud CLI. They validate the
installation and AWS permissions, request standard CDK bootstrap when missing,
and confirm owned resources before teardown. See [cloud operations](../infrastructure/README.md)
for supported exercises, retained data and recovery. AWS problem-template authoring
commands do not deploy the competition platform.

Use `bun run pack --help` for authoring. Local activation records do
not add a pack to the event catalog. The generic catalog/workbench exposes 26 current definitions (17 Compose problems) and one terminal
declarations. Representative real Docker/browser checks on earlier snapshots covered SQL and PostgreSQL
terminal checkpoints, team separation and preserved work after restart; they do
not prove complete play-throughs of every problem. AWS-service problems are
cloud-only and cannot be enabled through the local entrypoint.
