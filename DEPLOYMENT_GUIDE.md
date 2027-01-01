# TenkaCloud deployment guide

Use `make local` to host on your computer. To host for one or many organizations, run the shared
service on AWS Lambda or Cloudflare Workers with `tenkacloud deploy aws`, or on Google Cloud, Azure, ECS or a
machine of your own with `tenkacloud cloud serve`.
The [README installation guide](./README.md#host-on-your-pc) covers installation and a first event.

The `tenkacloud deploy` command is available starting with the release after v3.2.0.

## Local hosting

```bash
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

The host executable carries the shared service: the same rules, interfaces and HTTP contracts,
with the data of every organization in one database: Turso or another libSQL server, or on Workers
also Cloudflare's own D1. AWS exercises and the Cryptography Battle run there. Docker/Compose exercises need local hosting.

| Where it runs | How | Section |
| --- | --- | --- |
| AWS Lambda | `tenkacloud deploy aws` puts it there. Costs next to nothing while nobody uses it | [Deploy to AWS Lambda](#deploy-to-aws-lambda) |
| Cloudflare Workers | `tenkacloud deploy cloudflare` puts it there. Needs no other service, and is made to fit Cloudflare's free plan | [Deploy to Workers](#deploy-to-workers-and-add-an-organization) |
| AWS (ECS), Google Cloud, Azure | A template that you apply with the platform's own tool | [Run it in another cloud](#run-it-in-another-cloud) |
| Sakura Cloud, or any Linux machine | `cloud serve` behind a proxy that ends TLS | [Run it on a machine](#run-it-on-a-machine) |

Who may reach what in each of them is described in the [access
design](./docs/architecture/cloud-access.md). Read it before you choose.

This is a **preview**. In a real AWS account with a database on Turso, earlier deployment and removal commands
have been tried, but no event. Everything else has been exercised with local stand-ins only: a local
database, Cloudflare's local runtime, a local container and an imitation of AWS.
Rehearse one event from its creation to its removal before you invite participants.

The cloud that runs the service, the database and the resources of the problems are charged to you.

### Deploy to AWS Lambda

Install the release with `brew install susumutomita/tap/tenkacloud`. No checkout or build is required.
Run `tenkacloud deploy` to choose a destination. Without a terminal this only lists the choices.
The AWS command offers to install missing AWS and Turso tools through Homebrew with permission.
Sign in through your browser. The service is named `main` unless you choose another name with `--name`.

Use an account that holds nothing else. To try problems with a single account, you can also add it as a
competitor account: the console says what a problem could then read, and asks. Never do that for an
event with others.

```bash
tenkacloud deploy aws
```

The first time, a browser opens in which you sign in to Turso or sign up there. The free plan is
enough to begin with. Then the command shows the account, the region, the database, what it creates
and what that costs, and asks once. Nothing is created before you agree, on a Mac the download of the matching Linux release also waits for consent.
TenkaCloud checks SHA256SUMS and caches the archive in `TENKACLOUD_HOME/executables/<version>/`.
It prints two addresses and the service key file location. On first use the organizer screen
opens signed in. Only your private terminal shows the organizer key.
If the browser cannot open, follow the printed recovery command in your own terminal.

After redeploying, use your existing organizer key or company sign-in. If you lost the key, run the command printed last, usually `tenkacloud reset aws` or `tenkacloud reset cloudflare`. Confirming signs out all organizers of the selected organization and shows the new key only in your terminal. If AWS blocks the default region and allows just one alternative, deployment and reset both use that region.

**Back up the key file.** It
seals the keys of the teams, and nothing else can replace it.

It creates the database `tenkacloud-main` on Turso and keeps its token in the Parameter Store of your
AWS account, next to the key of the service. The next `tenkacloud deploy aws` and `tenkacloud destroy aws` find all of it
there, on any machine that is signed in to the account, and ask for nothing but your agreement.

**The region** is the one of your AWS CLI. The organization of an AWS account can forbid regions, and a
new account can belong to one that AWS set up. If yours is forbidden and only one other region is
allowed, the command says so and goes on there. If there are several, it lists them, and you name one
with `tenkacloud deploy aws --region ap-southeast-2`. Say the same to `tenkacloud destroy aws` then.

**The database** goes to the same region, or to the nearest one that Turso offers. Turso keeps the
databases of a group in one place, so if your databases are somewhere else, the command makes a second
group there. If Turso does not allow that, the new database goes where the others are, and the command
says so. Once there are two groups, `turso db create` needs `--group` for your other projects. A
database cannot be moved, and one that is there already stays where it is. To begin again near the
service, without the data: `tenkacloud destroy aws`, `turso db destroy tenkacloud-main`, `tenkacloud deploy aws`.

| You want | Command |
| --- | --- |
| More people than 100 | `tenkacloud deploy aws --people 300` |
| Another limit of what it may cost | `tenkacloud deploy aws --dollars 20` |
| Mail when the service closes itself | `tenkacloud deploy aws --mail you@example.com` |
| A second service in the account | `tenkacloud deploy aws --name second`. It gets a database of its own |
| A database that you have | Set `TURSO_DATABASE_URL` and `TURSO_AUTH_TOKEN`, then `tenkacloud deploy aws` |
| Another token of the database | Set `TURSO_AUTH_TOKEN` only, then `tenkacloud deploy aws` |
| The latest problems | `brew upgrade tenkacloud`, then `tenkacloud deploy aws`. Each release includes its own catalog |
| Your own problems | `tenkacloud pack add ./my-problems`, then `tenkacloud deploy aws`. [What it says about them](docs/site/operate/deploy-paths/page.mdx) |
| A newer version | Run `brew upgrade tenkacloud`, then `tenkacloud deploy aws` again. Data and addresses stay |
| Everything deleted | `tenkacloud destroy aws`. The database and the key file stay |

New events play the latest problems. An event that is not over keeps the problems that it was made
with.

What runs there is one function with this executable, two HTTP APIs of Amazon API Gateway in front of
it, and a clock that wakes it each minute for deployments, scoring and schedules. There is no
CloudFront, no domain, no server and no database in the account.

**What it costs.** AWS bills what is used. In a rehearsal on one machine, 100 people played a Battle
for a minute and used 134 seconds of function time in 2,244 requests. By the list prices of 2026, two
hours of that cost about one US dollar at most, and most of it falls under the monthly free amount of
AWS Lambda. While nobody plays, the clock and about 60 MB of storage remain. The database is billed by
Turso, and what problems create in the competitors' accounts is billed there.

**What limits the bill.** An alarm estimates each minute what the last twelve hours cost: requests,
data and function time, by list prices and without the free amounts. When that is more than
`--dollars` (5 at first, or a twentieth of `--people`), both addresses refuse nearly everything until
you deploy again. This limits an attack and does not stop it at an exact amount: AWS counts with a
delay of some minutes, in which a large attack can cost some 20 dollars more. AWS does not say whether
it bills the requests that a closed address refuses. Set a budget in AWS Budgets, too.

Exercises in AWS accounts of the competitors need no further option. The function has a role that may
only assume the roles which those accounts created for it, see [AWS exercises](#aws-exercises).

### Before the first deployment to Workers or a container

Install the release as above. For Workers [create your token](https://dash.cloudflare.com/profile/api-tokens).

Set these variables in your environment. Do not pass the tokens as command arguments and do not
store them in the repository.

| Variable | Value |
| --- | --- |
| `CLOUDFLARE_ACCOUNT_ID` | The account to deploy to. Only for Workers |
| `CLOUDFLARE_API_TOKEN` | A token of this account with the permissions *Workers Scripts: Edit* and *D1: Edit*. With a database at Turso the first one is enough. Only for Workers |
| `TURSO_DATABASE_URL` | A new, empty database with one primary and no read replica. On Workers leave it out to use D1 |
| `TURSO_AUTH_TOKEN` | A token that may write to this database |

### Deploy to Workers and add an organization

```bash
tenkacloud deploy cloudflare --name my-service
```

Review the account and costs before agreeing. The first deployment creates `main` and opens the
organizer screen. To add another organization later, run
`tenkacloud cloud create --name my-service --organization alpha` in your own terminal.

The first deployment creates the key of the service and says where. **Back this file up.** It
seals the keys of the teams and derives the ExternalIds that competitors' AWS accounts trust,
and nothing else can replace it. The command to add an organization shows the organizer key of the organization
once.

The same `tenkacloud deploy cloudflare` with the same name replaces the code later and keeps the data. Finish
running events first when the new executable carries other Battles. Name the options of the
earlier deployment again.

| You want | Options |
| --- | --- |
| Domains of your own | `--admin-domain`, `--participant-domain` |
| AWS exercises | `--aws-account`, `--aws-region`, see below |
| Sign-in only with an identity provider | `--require-identity`; `cloud create --issuer … --client-id …` connects one to an organization. [What each provider needs](./docs/site/operate/company-sign-in/page.mdx) |
| Cloudflare Access in front of the service | `--access-team`, `--access-admin`, `--access-participant` |
| Practice without an invitation | `--practice-battle` and `--practice-seats`, and `--practice-minutes` if not 30 |
| Exercises in Google Cloud, Azure and Sakura Cloud | `--other-clouds` |

#### The database: D1 or Turso

Without `TURSO_DATABASE_URL` the first deployment creates the D1 database `tenkacloud-my-service` in the
same Cloudflare account, and every later command finds it by `--name my-service`. With
`TURSO_DATABASE_URL` and `TURSO_AUTH_TOKEN` the service uses that database, and every later command needs
both variables. The rules, the addresses and the options are the same.

A deployment that would change the database of a running service is refused. To move it, finish the
events, write each organization into a file with `cloud export --close`, take the service out with
`destroy cloudflare`, deploy it again with the other database, and `cloud restore` the files there. The key
file and the `workers.dev` addresses stay the same.

With D1 one object of Cloudflare Durable Objects does the work of each address, near the database. It
stays in memory while people use the service. Otherwise many requests would first have to start the
rules and read the event, for which the free plan leaves no time.

#### On Cloudflare's free plan

Without the Turso variables the service needs a Cloudflare account and nothing else. **No event has been
held on a real free account yet**, so rehearse with your own first. What is known so far comes from
[Cloudflare's local runtime](./rust/README.md#what-was-measured):

- The Worker itself stayed below 3 ms of processor time per request. The plan allows it 10 ms.
- The object needs 1 to 8 ms for most requests, up to 25 ms to create an event for 20 teams, up to
  70 ms to prepare it, and up to 90 ms for the first request after a pause. Cloudflare's pages do not
  agree on whether an object may use 10 ms or 30 s on the free plan. If it is 10 ms, these can fail.

| The free plan allows each day | How far that goes |
| --- | --- |
| 100,000 requests to Workers, and as many to Durable Objects | A Battle with 100 people for about 50 minutes, or with 50 people for about 1 hour 40 minutes |
| 100,000 rows written to D1 | Such a Battle writes about 30,000 before its requests are used up |
| 5,000,000 rows read from D1 | It reads about 600,000 |
| 13,000 GB-seconds of Durable Objects | Both addresses in use for about 14 hours |

Cloudflare counts for the whole account and begins again at 00:00 UTC. Once a limit is reached, requests
fail until then. The paid plan of 5 dollars a month has no daily limits and bills what goes beyond
its monthly amounts.

A Battle keeps the state of a match in one row, which can hold 1.9 MB in D1 and 5 MB at Turso. A move
that would make it larger is refused, and the match stays as it was.

**What it costs.** On a paid plan, by the list prices of December 2026 and without free amounts, 100 people who play for
30 minutes cost about 0.03 US dollars beyond the 5 dollars a month of the Workers plan. That is
calculated from [what was measured](./rust/README.md#what-was-measured), not a bill.

`tenkacloud help` describes every option. The [deployment
manual](./docs/site/operate/deploy-paths/page.mdx)
explains practice seats, other clouds, and how to back up, restore and move an organization.

### Run it in another cloud

`tenkacloud cloud template` prints a template for the platform's own tool. TenkaCloud never sees
your credentials for that platform. The template creates the network entrance, the identity of the
service with the least permissions, the log and the containers. Its parameters are the domains, AWS
exercises, sign-in only with an identity provider, practice and exercises in other clouds; its
comments describe each of them. They do not set the options for Cloudflare Access.

1. Create the key of the service. The command says in which file it is. **Back this file up.**

   ```bash
   tenkacloud cloud key --name my-service
   ```

2. **Google Cloud and Azure** use the public Linux x64 image for the installed release.
   Print the template with `tenkacloud cloud template --for google` or
   `tenkacloud cloud template --for azure`. The command checks the manifest digest and writes
   it as the default. No Docker build or private registry is needed. If lookup fails,
   `--custom-image` skips the lookup and requires you to pass `image` when applying.
   For a private Azure Container Registry also pass `registryName`.
   See the [steps for each platform](./docs/site/operate/deploy-paths/page.mdx#shared-service-platforms).

   **Amazon ECS or a custom image only.** Build from the Linux x64 executable of this release
   on a Linux x64 host. The image holds no secret.

   ```bash
   mkdir image && cp "$(command -v tenkacloud)" image/
   ```

   ```bash
   tenkacloud cloud template --for image > image/Dockerfile
   ```

   ```bash
   docker build --platform linux/amd64 --tag "$REGISTRY/tenkacloud:1" image
   ```

   ```bash
   docker push "$REGISTRY/tenkacloud:1"
   ```

3. Put the content of the key file and the token of the database into the platform's store of
   secrets, as the table below says.

4. Print the template, read it and apply it.

5. Add an organization with `tenkacloud cloud create`, as on Workers.

| | AWS | Google Cloud | Azure |
| --- | --- | --- | --- |
| Template | `--for aws`, CloudFormation | `--for google`, Terraform | `--for azure`, Bicep |
| Runs on | ECS with Fargate and a load balancer | Cloud Run | Container Apps |
| Registry | ECR | Public GHCR or your Artifact Registry | Public GHCR or your Container Registry |
| Secrets | Two of Secrets Manager; pass their ARNs | Two of Secret Manager; pass their names | `service-key` and `database-token` in a Key Vault with role-based access |
| Addresses | Your own two names and a certificate of ACM | `run.app`, shown as outputs | `azurecontainerapps.io`, shown as outputs |
| Limit organizers to some addresses | `OrganizersFrom` | Not in the template | `organizersFrom` |
| Apply | `aws cloudformation deploy --capabilities CAPABILITY_NAMED_IAM` | `terraform apply` | `az deployment group create` |

For the public image, update the executable and generate the template again. For your own
image, push it under a new tag. Apply the template again with the same settings. Two versions run next to each other for a moment, which is safe: they share the database.

For exercises in AWS:

- **On AWS** set `CompetitorAccounts` to `yes`. The service uses the role of its task, and there is no
  access key.
- **On Google Cloud** apply the template once without `aws_account`. Deploy the template of `cloud
  aws-operator` into your AWS account, with its parameter `GoogleServiceAccountId` set to the output
  `service_account_id`. Then apply the first template again with `aws_account`. There is no access
  key here either.
- **On Azure** deploy the template of `cloud aws-operator`, create an access key of its user, put
  it into the Key Vault as `aws-secret-access-key`, and set `awsAccount` and `awsAccessKeyId`.

### Run it on a machine

First [install the released Linux executable and verify the checksum](./docs/site/operate/deploy-paths/page.mdx#linux-server).
`tenkacloud cloud template --for machine` prints a systemd unit for a server of Sakura Cloud, EC2 or
any other Linux machine. Its comments say which file holds the settings, and how a proxy such as
Caddy ends TLS in front of it. `tenkacloud help` lists the options of `cloud serve`; each of them can
also be a variable, such as `TENKACLOUD_ADMIN_ORIGIN` for `--admin-origin`.

The image of the section above also runs on other container platforms that end TLS and pass the
original `Host` header. Run one container for organizers with `TENKACLOUD_ROLE=admin` and one for
participants with `TENKACLOUD_ROLE=participant`; each listens at the port that `PORT` names. Keep one
of the organizers' running all the time, because it goes on with deployments, scoring and
schedules. If the platform tells the addresses only after it has created the containers, as AppRun
of Sakura Cloud does, start with any two `https` addresses and set the real ones afterwards.

### AWS exercises

On AWS and Google Cloud the service enters AWS as a role, see above, and step 3 is all that is left.
Everywhere else it acts through one AWS user of yours, which may do nothing but assume the roles of
the competitors' accounts:

1. Deploy the CloudFormation template that `tenkacloud cloud aws-operator` prints into an AWS
   account of yours. Create an access key for its user `TenkaCloud-Operator`.
2. Set `TENKACLOUD_AWS_ACCESS_KEY_ID` and `TENKACLOUD_AWS_SECRET_ACCESS_KEY`, and run
   `tenkacloud deploy cloudflare` or `cloud serve` with `--aws-account` and `--aws-region`.
3. Organizers connect each competitor account. On AWS Lambda the console opens CloudFormation with
   everything filled in, and elsewhere it shows the template and the values. See
   [Set up an AWS account for the competition](./infrastructure/templates/README.md).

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
tenkacloud destroy cloudflare --name my-service --yes
```

This takes the Workers out of the account. `tenkacloud destroy aws` deletes the service on AWS Lambda, and
refuses while environments of its exercises are left. In another cloud, delete what the template created with
the same tool. The database, also one in D1, and the key file stay until you delete
them. The bootstrap roles in the competitors' accounts belong to their owners, who delete them.
Retained data and resources can continue to incur charges.

## Previous AWS hosting

Versions before December 2026 hosted on AWS with Amazon Cognito, DynamoDB and Step Functions. This
repository no longer contains that hosting, and today's `make deploy` and `make destroy` do not know
it. An existing installation keeps running, and **nothing is migrated**: its events,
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
