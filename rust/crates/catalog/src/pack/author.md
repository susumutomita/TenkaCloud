# Make a TenkaCloud challenge

Work in this pack, including when you just created it. Keep the original examples.
Choose the audience, situation, first action and success condition from the topic.
Ask one question only if essential information is missing. Prefer a small local exercise.

## Files

- Copy the matching example to problems/challenges/<id>/ (or problems/battles/<id>/ for a battle).
- Use a new 3–32 character lowercase ID with digits and hyphens, starting with a letter or digit.
- Match the directory, metadata.json id, template problem tags and tests. Rename Compose services too.
- Keep tenkacloud-pack.json requiredRuntimes in sync.
- `tenkacloud pack schema` prints every field of metadata.json. Use no other field.
- Write name, shortDescription, description and instructions in the user's language. Unless that is
  English, include i18n.en with its hints.
- Explain the situation, goal, first action, workspace and what to submit, in that order.
  Do not disclose the answer, the weakness or how the verifier works.
- Participants never see description, which is for organizers. Explain the solution in writeup. It
  appears after a challenge is solved.
- Give progressive hints (idea, example, steps) with increasing penalties. Award 100 points.
- Use a fresh answer per environment. Never put a fixed answer in the problem.

## AWS

- Follow first-secret. Set cfnParameters.FlagSeed to __RANDOM_PASSWORD__. Every parameter with that
  value gets 32 random letters and digits of its own, so wrong answers can look like the right one.
- Declare NamePrefix, TenkaCloudAccountId, ExternalId and FlagSeed. Prefix names with NamePrefix.
- Keep the ExternalId condition, role tags and ParticipantViewerRole. Limit reads to problem resources.
- Output ParticipantViewerRoleArn, ParameterName for the local console and the flag output named in scoring.
- The lab opens only the parameter that ParameterName outputs. Put all that participants have to read
  into its value, at most 4 KB: one text can hold several files. Anything else takes the AWS CLI on their computer.
- Use only what the local Simulator creates, such as SSM parameters, IAM roles, Lambda functions and
  S3 buckets without objects. Custom resources do not work. While TenkaCloud runs,
  `tenkacloud pack add .` names what it cannot create and lists all that it can.
- If the topic needs more, keep the lesson and move the data to a supported resource, or use Docker.
  Tell the author what you changed.
- tests/flag.json tests the scoring of this metadata.json without a deployment. Each test has a name,
  the outputs of an imagined stack, and what is expected. Use the output that scoring names.

## Docker

- Follow free-coffee. `tenkacloud pack init <new folder> --runtime docker/compose` writes this example. Use docker/compose with entry, challengeEndpoints, verifyUrl and secretEnv.
- Publish only to 127.0.0.1. Use a healthcheck and run as non-root. Keep the verifier separate.
- POST /verify receives {"submission":"answer","context":{"teamId":"team","problemId":"id"}}.
  Return HTTP 200 and {"correct":true} or {"correct":false}. Echo checkpointId for multi-verify.
- Use the generated secretEnv variable. Files like secrets.mjs and server.key are excluded.
- Review code and obtain permission before running it. With approval, start Compose locally, check
  a wrong and a right submission and always stop it. Report skipped checks.

## Finish

Run `tenkacloud pack validate .` after every change and `tenkacloud pack test .`. Fix every error.
For a local registration requested by the author, run `tenkacloud pack add .` after review.
If it says that your challenge cannot be played on this computer, fix the reason and add it again.
If it says that this is not checked yet, tell the author so: start `tenkacloud`, then add it again.
Make sure a newcomer can name the first action. Give one line with the local start command and title.
Do not deploy to a real cloud, publish, push or write credentials.
