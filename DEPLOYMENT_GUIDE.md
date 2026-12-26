# TenkaCloud deployment guide

Use `make local` to host on your computer, or `tenkacloud cloud deploy` to host on Cloudflare
Workers for one or many organizations.
The [README quickstart](./README.md#quickstart) covers installation and a first event.

## Local hosting

```bash
make install
make local
```

Each interactive `make local` start shows a fresh organizer key once and revokes
the previous organizer key and sessions. To rotate it while the host runs, use
`make local-reset` in another interactive terminal with the same data directory.
Events, scores and participant data remain. Noninteractive and public/container
starts keep existing keys without printing them to logs.
`make down` stops owned runtimes and preserves their data. The event's Teardown
action removes its problem environments.

`make local-clear` confirms deletion of competition history and owned Docker exercise data; it is separate from stop and organizer-key rotation.

## Cloud hosting

The host executable carries the shared service: the same rules, interfaces and HTTP contracts
on Cloudflare Workers, with the data of every organization in one libSQL database such as
Turso. AWS exercises and the Cryptography Battle run there. Docker/Compose exercises need local
hosting.

This is a **preview**. It has been exercised in Cloudflare's local runtime with a local
database, not with a real Cloudflare account, a hosted database or real AWS accounts. Rehearse
one event from its creation to its removal before you invite participants.

### Before the first deployment

Build the executable with the problems that you want to offer:

```bash
make install
make catalog-download
make tenkacloud
```

Set these variables in your environment. Do not pass the tokens as command arguments and do not
store them in the repository.

| Variable | Value |
| --- | --- |
| `CLOUDFLARE_ACCOUNT_ID` | The account to deploy to |
| `CLOUDFLARE_API_TOKEN` | A token that may edit Workers scripts of this account |
| `TURSO_DATABASE_URL` | A new, empty database with one primary and no read replica |
| `TURSO_AUTH_TOKEN` | A token that may write to this database |

### Deploy and add an organization

```bash
rust/target/release/tenkacloud cloud deploy --name my-service
rust/target/release/tenkacloud cloud create --organization alpha
```

The first deployment creates the key of the service and says where. **Back this file up.** It
seals the keys of the teams and derives the ExternalIds that competitors' AWS accounts trust,
and nothing else can replace it. The second command shows the organizer key of the organization
once.

The same `cloud deploy` with the same name replaces the code later and keeps the data. Finish
running events first when the new executable carries other Battles. Name the options of the
earlier deployment again.

| You want | Options |
| --- | --- |
| Domains of your own | `--admin-domain`, `--participant-domain` |
| AWS exercises | `--aws-account`, `--aws-region`, see below |
| Sign-in only with an identity provider | `--require-identity`; `cloud create --issuer … --client-id …` connects one to an organization |
| Cloudflare Access in front of the service | `--access-team`, `--access-admin`, `--access-participant` |
| Practice without an invitation | `--practice-seats`, `--practice-minutes` |
| Exercises in Google Cloud, Azure and Sakura Cloud | `--other-clouds` |

`tenkacloud help` describes every option. The [deployment
manual](./apps/developer-portal/src/app/developers/docs/operate/deploy-paths/page.mdx)
explains practice seats, other clouds, and how to back up, restore and move an organization.

### AWS exercises

The service acts through one AWS user of yours, which may do nothing but assume the roles of
the competitors' accounts:

1. Deploy the CloudFormation template that `tenkacloud cloud aws-operator` prints into an AWS
   account of yours. Create an access key for its user `TenkaCloud-Operator`.
2. Set `TENKACLOUD_AWS_ACCESS_KEY_ID` and `TENKACLOUD_AWS_SECRET_ACCESS_KEY`, and run
   `cloud deploy` with `--aws-account` and `--aws-region`.
3. Organizers register each competitor account. Its owner deploys the
   [competitor bootstrap](./infrastructure/templates/README.md) with the displayed operator
   account, role name and ExternalId. Verify the account before you select it for a team.

Use a separate competitor account for events with third-party participants. Teams that share an
account see and open only their own stack, but IAM and the quotas of the account are shared;
different regions do not change that. The Cryptography Battle needs no competitor account when
score stealing is disabled.

### Verify a first event

Create a test event and team, prepare a supported problem, sign in to the participant portal,
submit an answer and verify its score. Then run the event's Teardown and check in the
competitor's account that the stack is gone.

### Remove the service

Finish the events and their Teardown first, because the service can no longer delete a stack
after it is gone.

```bash
rust/target/release/tenkacloud cloud remove --name my-service --yes
```

This takes the Workers out of the account. The database and the key file stay until you delete
them. The bootstrap roles in the competitors' accounts belong to their owners, who delete them.
Retained data and resources can continue to incur charges.

## Previous AWS hosting

Earlier versions could host on AWS Lambda with `make deploy`. This repository no longer contains
that hosting. An existing installation keeps running, and **nothing is migrated**: its events,
teams and scores stay there.

1. Finish every event in the installation, and keep the results that you need.
2. Run the Teardown of each event. Check that no exercise stack is left in the competitors'
   accounts.
3. Remove the platform with the version that you deployed. If you do not know it, use the last
   version that contained the hosting. Work in a separate clone, so that your checkout and its
   local events stay as they are:

   ```bash
   git clone https://github.com/susumutomita/TenkaCloud.git tenkacloud-previous
   ```

   ```bash
   cd tenkacloud-previous
   ```

   ```bash
   git switch --detach "$(git log -1 --diff-filter=D --format=%H -- infrastructure/README.md)^"
   ```

4. Run `make install` in that clone. Copy your `infrastructure/environments/<environment>/.env`
   into it, select the AWS profile of the installation, and follow the teardown section of the
   `infrastructure/README.md` there. `make destroy ENV=<environment>` shows the account, region
   and owned targets before it deletes them.

If you deployed from the AWS console with the CloudFormation launcher (`cloud-pipeline.yaml`), do
steps 1 and 2, and let its CodeBuild project remove the platform instead of steps 3 and 4:

1. Open the URL in the launcher stack's output `StartBuildConsoleUrl`, and choose **Start build
   with overrides**.
2. Look at the environment variable `REPO_REF`. Keep a full commit SHA as it is. If it names a
   branch such as `main`, the build stops before it changes anything, because the branch no longer
   contains the hosting. Override it with the full SHA of the version that you deployed. If you do
   not know it, follow step 3 above and use what `git rev-parse HEAD` prints.
3. Set `ACTION` to `destroy`, check that the project belongs to the account, region and environment
   to remove, and start the build. It deletes the platform without asking again.
4. When the build log says `Teardown finished`, delete the launcher stack. It still has the build
   project and its deployment role, whose permissions are broad and include IAM.

`make destroy` leaves an external Turso database; `make destroy-all` also deletes the rows that
the installation owns. The bucket of source archives, the shared `CDKToolkit` and the roles that
competitors created stay in both cases. Delete them yourself after you have checked that nothing
else uses them.
