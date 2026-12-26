# Problem packs in a Git repository of their own

A pack is a directory, so it can live in any repository and be hosted together with
other problems. The
[pack tutorial](../../apps/developer-portal/src/app/developers/docs/tutorials/first-pack/page.mdx)
explains how to write one; [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge)
is the competition catalog.

## Create and validate

```bash
tenkacloud pack init /path/to/my-pack
tenkacloud pack validate /path/to/my-pack
```

Complete the scaffold's problem and provider artifact, add tests, then validate
again. A manifest and placeholder are not a playable exercise. Rehearse with
`tenkacloud start --catalog /path/to/my-pack`, which hosts the problems of this pack only.

`tenkacloud pack validate` ends with 1 for an invalid pack and with 2 when there was nothing to
judge, so it can run in the CI of the pack's repository. `--json` prints the findings for tools.

## Host a reviewed revision

Publish the pack to your own repository after reviewing it. An organizer names it in
`catalog-sources.json`, with the full 40-character commit SHA that they reviewed:

```json
{
  "schemaVersion": 1,
  "sources": [
    { "url": "https://github.com/<you>/my-pack", "ref": "<full-40-character-sha>" }
  ]
}
```

The [source contract](../../apps/developer-portal/src/app/developers/docs/operate/use-existing-pack/page.mdx)
has the schema and more examples. The host fetches with Git over HTTPS with hooks disabled, runs no
code of the pack while it does, and keeps an immutable snapshot with the resolved commit and a content
digest. Saved events keep the snapshot that they were created with.

To take the pack away, remove its entry and start the host again. That tears down neither an AWS
stack nor a running exercise; use the Teardown of the event first.

## Private content

Keep company problems and pre-publication event content in a dedicated local directory. Obtain a private repository checkout using your normal authorized Git workflow, then add `{ "path": "../my-private-problems" }` to `catalog-sources.json`'s `sources`. Relative paths resolve from that configuration file. Public HTTPS Git entries and multiple local directories can coexist. Every start validates and snapshots these sources, including uncommitted changes; metadata discovery builds the list automatically. Duplicate IDs fail without replacing the previous selection. Direct private Git authentication is unsupported: the HTTPS fetcher disables credential helpers, and SSH and embedded URL credentials are refused. `problems/` is a generated build view; do not edit it as an input.

Local copying excludes dot entries (including `.git` and `.env`), dependency/build trees, conventional credentials/secret names and private-key extensions. Included symlinks and special files fail. Use a directory containing only intended teaching assets: arbitrary embedded secrets cannot be detected. Existing catalog metadata/schema and pack validation still apply. See the [getting-started guide](../../apps/developer-portal/src/app/developers/docs/getting-started/page.mdx) for layout, exclusions, relative paths and maintenance details. Acquisition alone is not a live solving, scoring or teardown rehearsal.
