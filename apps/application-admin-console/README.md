# @TenkaCloud/application-admin-console

Console of the organizers of a competition. They create events, prepare the problems' environments, connect competitors' cloud accounts and support teams while the event runs. The same application runs on the local host and on the shared service: the `tenkacloud` executable embeds it, and `tenkacloud cloud deploy` uploads it with its Workers.

## Features

- **Event management** — create / list / detail (deploy progress, team ranking, schedule, progression gate)
- **Problem catalog** — browse / detail / assign to an Event
- **Competitor accounts** — register and verify competitor AWS accounts
- **Teams** — issue and rotate the login key of each team
- **Audit log** — the history of this organization's operations
- **Members** — invite people of the organization and change their roles (shared service)

i18n: Japanese and English.

## Local development

```sh
make install
make dev
# → http://localhost:5174
```

This starts the demo: sample data in the browser, with no server and no sign-in. `make build` builds the same demo, and it is published at `/admin-demo/` of the site.

The real console is a separate build (`vite.host.config.ts`). It reads `/runtime-config.json` from the host that serves it. Run `make local` from the monorepo root to try it.

## Commands

```sh
make dev      # dev server
make build    # type-check + production build
make preview  # serve dist/
make test     # vitest
make clean    # remove dist and node_modules
```

From the monorepo root:

```sh
bun run --filter @TenkaCloud/application-admin-console dev
bun run --filter @TenkaCloud/application-admin-console test
```

## See also

- [`/problems/`](../../problems/) — problem catalog
- [`CLAUDE.md`](../../CLAUDE.md) / [`AGENTS.md`](../../AGENTS.md) — architecture and project rules
