# Make a TenkaCloud challenge

Work in this pack, including when you just created it. Keep the original examples.
Choose the audience, situation, first action and success condition from the topic.
Ask one question only if essential information is missing. Prefer a small local exercise.

## Files

- Copy the matching example to problems/challenges/<id>/ (or problems/battles/<id>/ for a battle).
- Use a new 3–32 character lowercase ID with digits and hyphens, starting with a letter or digit.
- Match the directory, metadata.json id, template problem tags and tests. Rename Compose services too.
- Keep tenkacloud-pack.json requiredRuntimes in sync. See `tenkacloud pack schema`.
- Write title, shortDescription, description and instructions in the user's language and include i18n.en (use name for the English title).
- Explain the situation, goal, first action, workspace and what to submit, in that order.
  Do not disclose the answer, the weakness or how the verifier works.
- Give progressive hints (idea, example, steps) with increasing penalties. Award 100 points.
- Use a fresh answer per environment. Never put a fixed answer in the problem.

## AWS

- Follow first-secret. Set cfnParameters.FlagSeed to __RANDOM_PASSWORD__.
- Declare NamePrefix, TenkaCloudAccountId, ExternalId and FlagSeed. Prefix names with NamePrefix.
- Keep the ExternalId condition, role tags and ParticipantViewerRole. Limit reads to problem resources.
- Output ParticipantViewerRoleArn, ParameterName for the local console and the flag output named in scoring.
- Use only resources the local Simulator supports. Update tests/flag.json for the new output.

## Docker

- Follow free-coffee. Use docker/compose with entry, challengeEndpoints, verifyUrl and secretEnv.
- Publish only to 127.0.0.1. Use a healthcheck and run as non-root. Keep the verifier separate.
- POST /verify receives {"submission":"answer","context":{"teamId":"team","problemId":"id"}}.
  Return HTTP 200 and {"correct":true} or {"correct":false}. Echo checkpointId for multi-verify.
- Use the generated secretEnv variable. Files like secrets.mjs and server.key are excluded.
- Review code and obtain permission before running it. With approval, start Compose locally, check
  a wrong and a right submission and always stop it. Report skipped checks.

## Finish

Run `tenkacloud pack validate .` after every change and `tenkacloud pack test .`. Fix every error.
For a local registration requested by the author, run `tenkacloud pack add .` after review.
Make sure a newcomer can name the first action. Give one line with the local start command and title.
Do not deploy to a real cloud, publish, push or write credentials.
