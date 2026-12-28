# Competition hosting architecture

This document explains responsibilities, code structure and trust boundaries.
Routes, schemas, limits and catalog membership belong to their implementation and
contract tests; runtime verification records describe what was actually exercised.

## Current responsibilities

- One executable, the [Rust host](../../rust/README.md), serves the organizer and participant
  applications and runs the competition
- The local organizer key is separate from event-owned participant team keys
- The participant portal exchanges a team key for a token that ends after twelve hours. The
  token is the key sealed by a server-held secret, so sessions need no table and
  rotating the key ends its sessions. The secret is derived from the host key, or on
  the shared service from the service's key
- Problems live in catalogs, not here. This repository only has made-up samples for its tests.
  A problem brings its rules and panels as finished files, which run once the organizer
  [allows its source to run code](../../docs/site/operate/use-existing-pack/page.mdx)
- Event/team state, operation ownership, scores, receipts and authentication live
  in local SQLite with private original key files
- [On-demand jobs](../../rust/crates/core/src/environments.rs) retain owned
  environments while participants start, resume and stop them; no automatic eviction
  or reset occurs
- [Container budgets](../../rust/crates/docker/src/budget.rs) and
  [runtime ports](../../rust/crates/docker/src/ports.rs) enforce resource admission;
  authored Compose limits and historical event lifecycles remain distinct
- Runtime adapters manage owned Docker environments, the in-process Battle and
  coordination exercises; HTTP boundaries do not trust a submitted team identity
- Accepted operation/ownership state is retained before external work; uncertain
  outcomes remain visible and recoverable
- Verifiers judge submissions; the platform serializes and persists scoring,
  progress and retry receipts before replying

`make local` starts the managed runtime. `make down` stops owned local runtimes
and preserves data. New on-demand Docker jobs remain stopped after startup until
participants resume them. Stop retains writable layers and volumes, not RAM.
It does not reset the event clock or delete AWS exercise
stacks. Explicit event teardown and ordinary shutdown are separate operations.

## Storage and the shared service

Local hosting uses SQLite. `tenkacloud cloud deploy` puts the same rules on Cloudflare
Workers, one script for organizers and one for participants, for any number of
organizations. Each organization has its own rows in one database: a libSQL server such as Turso, or
Cloudflare's D1.
No Worker, database or queue exists per organization, and memory of a Worker is never the
only copy of a decision: an answer leaves after its rows are committed. A lease admits one
writer per organization, and a Cron Trigger continues deployments, scoring and schedules.

With Turso every process of a Worker runs the rules. With D1 only one does for each script: a Durable
Object that stays in memory, to which the Worker passes each request. Starting the rules and reading an
organization takes more processor time than Cloudflare's free plan allows a request, and this way it
happens once and not in every new process. The object keeps nothing that the database does not have.

`make deploy` puts the executable itself on AWS Lambda, as one function that answers both applications
and that a clock wakes each minute. The function goes on with deployments and scoring after an answer
has left, for as long as the same call may last. Several run at once and share the database as the
Workers do. An alarm on the estimated cost of the last twelve hours has it close its own addresses.

`tenkacloud cloud serve` is the same service as a process, for a container platform or a machine.
It keeps nothing on its machine either, so any number of them share the database. The [access design](cloud-access.md) says for each cloud who deploys it, as whom
it runs, where its secrets are and who can enter.

AWS exercises run in accounts of the competitors. The service has one AWS user or role, which may
only assume the roles of these accounts, and every role requires an ExternalId of the
organization that registered it. Deployment credentials are not participant credentials:
participants get temporary credentials of their own stack's viewer role, which a policy
narrows further and which end with the event. The [bootstrap of a competitor
account](../../infrastructure/templates/README.md) is a separate template that its owner
deploys. Teams may share an account: each one sees and opens only its own stack, but IAM and
the quotas of the account are shared. Use separate accounts when third parties participate.
Previously issued credentials can outlive the end of an event until they expire.

Exercises in Google Cloud, Azure and Sakura Cloud exist only where the operator deployed with
`--other-clouds`. Docker exercises stay on the local host. The [cloud
commands](../../rust/README.md) also export, restore, move and delete one organization.

Every change is tested on Cloudflare's local runtime, as a local process and as a function in a stand-in
for AWS, each with a local database. [What was measured](../../rust/README.md#what-was-measured) there
says nothing about real networks.

The earlier hosting on AWS with Cognito, DynamoDB and Step Functions was removed with this structure.
The [deployment guide](../../DEPLOYMENT_GUIDE.md#previous-aws-hosting) says how to remove an
installation of it.

## Runtime responsibility and evidence

The [Compose catalog adapter](../../rust/crates/docker/src/definition.rs) and
[rules of Battles](../../rust/crates/battle/src/definition.rs) connect
problem definitions to execution. The [cloud adapter](../../rust/crates/cloud/src/lib.rs)
decides which AWS and other cloud problems can be offered, and says why one cannot. Preserve capability failures, per-team verifier separation,
safe endpoint routing and native hardware requirements. Catalog visibility alone
is not execution evidence.

Synthetic allocation and lifecycle tests do not establish Docker performance or
machine capacity.

## Diagram sources

GitHub draws these files when you open them:

- [Logical responsibilities](diagrams/logical.mmd)
- [Local components](diagrams/local-components.mmd)
- [Shared service and AWS exercise boundary](diagrams/cloud-components.mmd)
- [Problem deployment](diagrams/problem-deployment.mmd)
- [Participant scoring](diagrams/participant-scoring.mmd)
- [State-preserving local lifecycle](diagrams/local-play-sequence.mmd)
