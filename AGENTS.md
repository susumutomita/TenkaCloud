# TenkaCloud

One Rust executable (`rust/`) hosts events locally (SQLite), on Cloudflare Workers + D1 or Turso, and as one AWS Lambda function + Turso. All of them share the same rules. Do not bring back CDK, Cognito, DynamoDB, Step Functions, SaaS/SBT, Node or Bun.

`problems/` is generated. Problems belong to the repositories named in `catalog-sources.json`; change them there.

English is the default for docs, UI and code. `*.ja.*` files and `ja.json` are translations: change both in one PR.
For other languages, batch translations before a release. Missing or outdated translations do not block a PR or release.
Run `cargo run --manifest-path rust/Cargo.toml -p tenkacloud-ui --example translations -- es` to list missing and changed UI keys.
In each app and shared UI, mirror the keys of `locales/en.json` in `locales/es.json`. Each leaf holds `{"source": "English at translation time", "text": "Translation"}`.
For problems, keep `metadata.json` unchanged. Put the complete translation of `i18n.en` in `i18n/es.json` and its English copy in `i18n/es.source.json`.
Append problem directories to the same command to check their texts too. Keep both files private. Never serve raw problem files.

## Keep

- There is one Simulator, [TenkaCloudSimulator](https://github.com/susumutomita/TenkaCloudSimulator). Never write another one in this repository. Add missing functionality there. Until the Rust port is ready, keep the existing in-page Simulator working without adding features.
- Problem solutions belong in the problem catalog. Computer teams may follow catalog instructions or sit out. Never put a solution in the product.
- Isolation between events and teams, organizer and participant authentication, mandatory `ExternalId`, least-privilege IAM. One exception: `--lan --unsafe-lan --unsafe-docker-lan` together drop network isolation between teams' Docker exercises in new events. Never authentication or data isolation.
- No `AdministratorAccess` for the app. Only `competitor-bootstrap.yaml` grants it, in a competitor's account.
- Cloud state lives in the database, never in the process.
- Rules take values and return values: what is allowed, what changes, how many points. The code that calls them reads and saves data, takes the time and random values, and turns JSON into values and back. `project` in `rust/crates/core/src/score.rs` shows the shape. Write every new rule this way.
- HTTP API, SQLite/Turso/D1 schema and `runtime-config.json` are contracts: change every producer and consumer in one PR.
- Data does not migrate by itself. Check the target and who owns a resource first.
- Destructive operations, releases, shared environments and secrets need explicit approval.
- Do not weaken tests, types, lint or config to pass. Do not hide errors behind empty values, mocks, fallbacks or fake success.
- Reuse before adding a process, table, permission or setting. One PR holds every part of one behavior.
- Never present unfinished or unverified work as working.

## Check

- `make before-commit` before each commit: lint, plus all tests if an uncommitted change can affect them. After the commit it tests nothing; use `make test`.
- Real AWS, devices and external services never block a merge. Report them as not verified.
- Issues and PRs follow "Issues and pull requests" in `CONTRIBUTING.md`. A person confirms the Issue before work starts and approves the PR. An AI review is neither.
