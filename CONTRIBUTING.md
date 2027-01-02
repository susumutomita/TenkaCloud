# Contributing

This guide is for changes to the platform. Problems belong to
[TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge) or to a
[catalog of your own](./docs/site/manual/problem-author/page.mdx).

## Prepare

Install Git, [rustup](https://rustup.rs) and a C compiler:

```bash
git clone https://github.com/<your-username>/TenkaCloud.git
cd TenkaCloud
make install
```

`make install` sets the Git hook that checks each commit. rustup installs the Rust version that
`rust/rust-toolchain.toml` names. Everything else is downloaded when a build or a check needs it,
pinned by digest in `rust/crates/build/parts.json`.

No change needs a cloud account to be developed and tested. Only problems that run containers need Docker.

| Command | What it does |
| --- | --- |
| `make deploy`, `make destroy` | Developer build and removal for AWS or `TO=cloudflare`. Both use the same commands as the release. Deploy fetches the current catalog. Review the account and costs before approving any change |
| `make local` | Builds everything and starts the host. `make down` stops it and keeps its data |
| `make lint` | Checks Markdown, JavaScript and JSON |
| `make test` | Checks the format and the rules of the Rust code, and runs every test |
| `make before-commit` | What the hook runs: `make lint`, and `make test` if an uncommitted change can affect it |
| `make help HELP_SCOPE=developer` | Lists every command |

## Where things are

| You change | Look at |
| --- | --- |
| Rules, the host, its interfaces, the shared service | [`rust/`](./rust/README.md), with a table of its crates |
| Who is responsible for what, and trust boundaries | [Architecture](./docs/architecture/README.md) |
| Who may reach what in each cloud | [Access design](./docs/architecture/cloud-access.md) |
| Screens: where a button goes and what comes first | [Screen design](./docs/architecture/screens.md) |
| What a competitor deploys into their AWS account | [`infrastructure/templates/`](./infrastructure/templates/README.md) |
| Which problems the host offers | `catalog-sources.json`. `make catalog-download` gets them, `problems/` is only a view of them |
| The manual on the web site | [`docs/site/`](./docs/site/) |

[AGENTS.md](./AGENTS.md) has the rules that every change must keep, for people and for agents.

## Make a change

1. Start from an [open Issue](https://github.com/susumutomita/TenkaCloud/issues), or open one.
2. Create a branch, read the code and its tests, and make the change with everything that it needs:
   screens, API, tests and documents. English is the default; change a Japanese translation with it.
3. Commit. The hook runs the checks.
4. Open a pull request with a title that says what works after the merge. The check `ci` runs `make lint`
   and `make test`. The executable is built, and events are held on it, only for a
   [release](./rust/README.md#releases).

## Issues and pull requests

- Begin with one or two sentences: who wants to do what, and what stops them. Not with the solution.
- Name a function before its abbreviation or number. Link the Issue, the specification and the code.
- One Issue, one topic. What can be fixed on its own gets its own Issue.
- Say what changes and how. Write "not verified" for what you did not check, and "no record found" if
  you looked for a real report and found none.
- Put what matters into the text. A link to a conversation with an AI fails the format check.
- Do not attach archives, binaries, installers, scripts or patches to comments.
- Contribute original or compatibly licensed work, without code of an employer, confidential documents,
  customer data, credentials or private competition content.
- Report a vulnerability [in private](./SECURITY.md).

A person confirms twice, and no check or AI review replaces that:

1. **The Issue**, before work starts: whoever is affected, or a maintainer, confirms the problem, its
   scope and what should work afterwards. Write that down in the Issue.
2. **The pull request**, before the merge: a maintainer reads the beginning, what was tried with which result, and what was not
   verified. For a change of the screen, they compare before and after.

Ask questions in [Discussions](https://github.com/susumutomita/TenkaCloud/discussions). Contributions
are released under the [Apache License 2.0](./LICENSE).
