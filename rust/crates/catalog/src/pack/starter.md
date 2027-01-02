# {id}

Open Claude Code or Codex here. Describe what players should learn and ask it to follow AGENTS.md.
The starter uses `{runtime}` and `{artifact}`. Review any generated code before running it.

1. Check with `tenkacloud pack validate .` and `tenkacloud pack test .`.
2. Run `tenkacloud start --catalog .` and select Play. Docker exercises require Docker.
3. To share, review the files and licenses, remove credentials and publish the pack in a Git repository.
   Give players the repository URL and exact commit. Never publish private state or credentials.

For a single AWS CloudFormation stack, keep the shared text in `instructions`. To add a paragraph for only one environment, set `environmentInstructions.simulator` or `environmentInstructions.aws` next to it. Provide the corresponding translations in `i18n.en`. Each language needs its own shared text. The host appends the matching public paragraph when it loads the problem. Selection depends on the stack runtime, in both solo play and team events. Existing events keep their pinned text. Without these fields, every line stays as written.
