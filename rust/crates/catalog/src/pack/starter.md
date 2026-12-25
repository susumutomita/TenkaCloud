# {id}

A TenkaCloud problem pack, created with `tenkacloud pack init`.

Runtime: `{runtime}` (artifact `{artifact}`).

## Layout

```text
tenkacloud-pack.json                # the manifest of the pack
problems/challenges/hello-world/
  metadata.json                     # what the platform knows about the problem
  {artifact}                        # what is deployed for each team
```

## Public author credits

Optionally add authors to the problem metadata, in display order:

```json
{ "authors": [{ "name": "Your public name", "profileUrl": "https://example.com/profile" }, { "name": "Co-author" }] }
```

Use only names and links that each author explicitly wants published. Omit `authors`
to leave the problem uncredited; do not infer names or emails from Git history.
Profile URLs must be absolute HTTP(S), without credentials or whitespace.
Credits are display text, never identity verification or authorization.

## Validate

```bash
tenkacloud pack validate <path-to-this-pack>
```

This reads the manifest, the metadata and the names of the artifacts. It deploys nothing.

## Rehearse

```bash
tenkacloud start --catalog <path-to-this-pack>
```

The host says why it cannot run a problem on this machine. Otherwise create an event with your
problem, solve it as a participant, and remove its environments. A pack that validates is not
yet a problem that can be played.

## Version

Change `version` in `tenkacloud-pack.json` (SemVer) with every change, and keep `core`
within the platform versions you have rehearsed with.

## Publish

Validate, commit, tag the pack version, and share the repository. An organizer names it in
their `catalog-sources.json`. A pack carries no credentials and no secrets.
