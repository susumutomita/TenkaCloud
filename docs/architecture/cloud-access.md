# Cloud access design

Who deploys the shared service in each cloud, as whom it runs, and who can reach what. The steps are
in the [deployment guide](../../DEPLOYMENT_GUIDE.md#cloud-hosting). What was tried with real accounts
is [at the end](#what-has-been-tested).

Two kinds of cloud accounts take part, and each can be a different cloud:

- **The operator's cloud** runs the organizers' and the participants' applications. Its data is in one
  database: a libSQL server such as Turso, or on Cloudflare also its D1.
- **The competitors' clouds** hold the environments of the problems.

Keep them in separate accounts for every event with other people.

## The operator's cloud

| Where it runs | Deployed with | How it enters AWS | Where its secrets are |
| --- | --- | --- | --- |
| Cloudflare Workers | `make deploy TO=cloudflare` | Access key of an IAM user | Secrets of Workers |
| AWS Lambda | `make deploy` | Role of the function, no key | Parameter Store, `SecureString` |
| AWS (ECS Fargate) | `cloud template --for aws`, CloudFormation | Task role, no key | Secrets Manager |
| Google Cloud (Cloud Run) | `cloud template --for google`, Terraform | Service account that becomes an AWS role, no key | Secret Manager |
| Azure (Container Apps) | `cloud template --for azure`, Bicep | Access key of an IAM user | Key Vault |
| A server, for example of Sakura Cloud | `cloud template --for machine`, systemd | Access key of an IAM user | A file that only root can read |
| Sakura Cloud AppRun | A container that you register in its control panel | Access key of an IAM user | Secret environment variables |

The developers of TenkaCloud get no access to any of these accounts. To AWS Lambda and Cloudflare the
executable deploys from the operator's own machine. For the others it only prints a template, which the
operator reads and applies with their own rights.

- **AWS Lambda** uses the sign-in of the AWS CLI. It needs CloudFormation, S3, Lambda, API Gateway, IAM
  roles, EventBridge Scheduler, CloudWatch, SNS and Parameter Store. It creates one stack and two
  secrets. The database is created with the operator's Turso command. TenkaCloud reads no Turso sign-in
  and keeps only the token of that one database.
- **Cloudflare** needs an API token that may only
  [edit Workers Scripts](https://developers.cloudflare.com/fundamentals/api/reference/permissions/) and,
  for a database there, D1 of that account. Give it an expiry date. The service never gets it. With this
  token `tenkacloud cloud` also reads and writes the database, so it is worth as much as a database
  token.

### What the running service may do

| Where | It may | It may not, for example |
| --- | --- | --- |
| AWS Lambda | Assume roles named `TenkaCloud-*` and `tc-*` with an ExternalId, read its own secrets and the templates for the competitors' accounts, close its own two addresses, write its log | Create or change resources of the account |
| AWS (ECS) | Assume the same roles in the same way | Read secrets. Another role does that when the task starts |
| Google Cloud | Read its two secrets | Other resources of the project. No key of the service account exists |
| Azure | Read the secrets of its Key Vault, pull its image | Other resources of the subscription |
| A server | Write into its own directory, as a user of its own | Files of other users, devices, kernel settings |

- Its AWS identity has a name that begins with `TenkaCloud-Operator`. With any other identity, such as
  an administrator, the service refuses to start.
- The container image runs without root and holds no secret and no shell.
- If the operator's own account is also a competitor account, the service can change that account
  through the competitor's role. See [the risks](../../infrastructure/templates/README.md#try-it-in-the-account-that-runs-tenkacloud).

### Who reaches the organizer console

A load balancer or proxy in front ends TLS. Never open the ports of the service to the internet:
`X-Forwarded-For` could then be forged, and the limit on wrong attempts would mean nothing.

| Where | How to limit the organizers' address |
| --- | --- |
| Cloudflare | Cloudflare Access with `--access-team`, `--access-admin` and `--access-participant`. The service itself also refuses what did not come through Access |
| AWS Lambda | Not by IP address. Use `--require-identity` |
| AWS (ECS) | `OrganizersFrom` in the template. Other addresses get 404 |
| Azure | `organizersFrom` in the template |
| Google Cloud | Use `--require-identity`, or put a load balancer with Cloud Armor in front |
| A server | The proxy. The template has an example for Caddy |
| Sakura Cloud AppRun | Its [packet filter](https://manual.sakura.ad.jp/cloud/apprun/about.html) |

For a company, use `--require-identity`: keys let nobody in, and each organization signs in with its own
OpenID Connect provider.

### Database token and service key

- **The database token** can read and write the rows of all organizations. With D1 there is none: only the
  service's own scripts are connected to the database, and Cloudflare's API token opens it from outside. The service separates them by
  organization ID, the database does not. The token that `make deploy` creates has no end date, because
  an event would stop when it ends. To replace it, run `make deploy` with the new one in
  `TURSO_AUTH_TOKEN`, then
  [invalidate the old one](https://docs.turso.tech/cli/db/tokens/invalidate).
- **The service key** seals the teams' keys and cloud connections in the database, signs sessions, and
  decides the ExternalId of each organization. A leaked database does not reveal the sealed values.
  - Back it up outside the cloud. Nothing can replace it.
  - Only the service and those who deploy it may read it.
  - No command changes it. If it leaks, start again with a new key and a new database, and have the
    competitors set their new ExternalId.

## The competitors' clouds

| Cloud | What the competitor creates | What the operator holds |
| --- | --- | --- |
| AWS | A role that trusts only the operator's account together with the ExternalId | Nothing. The service gets credentials for 15 minutes |
| Google Cloud | A Workload Identity pool and a service account that trust one identity | Nothing. The service gets a token for 1 hour |
| Azure | A service principal for one resource group | Its client secret |
| Sakura Cloud | An API key for AppRun only | The API key |

Prefer AWS or Google Cloud: no key is handed over, and the competitor ends the access by deleting the
role or the pool. Secrets of Azure and Sakura Cloud are stored encrypted and never shown again.

- **AWS.** The [competitor template](../../infrastructure/templates/README.md) creates the role with
  `AdministratorAccess`, because each problem needs other resources. So use an account that is only for
  the competition. An organizer of another organization cannot use the role, because their ExternalId
  differs. Participants get only the viewer role of their own stack, narrowed by a session policy, until
  the event ends. Nobody is shown credentials of the deployment role.
- **The link that creates this role.** On AWS Lambda the console offers a link to TenkaCloud, which leads on
  to CloudFormation with everything filled in. TenkaCloud signs it, and it ends after 30 days. The
  template stays in the private bucket: AWS reads it through an address that is signed for one hour.
  Whoever has the link sees the ExternalId and the role's name, but gets into no account with them: only
  the operator's account can assume the role. The template shows the ExternalId in the stack, because
  CloudFormation leaves hidden values out of a page that is filled in.
- **Google Cloud.** The service presents another AWS identity for each organization. The team's service
  account trusts exactly the identity that the console shows. If it also trusts others, nothing is
  deployed. With an access key the identity is
  `arn:aws:sts::<operator>:federated-user/<organization>`. With a role it is
  `arn:aws:sts::<operator>:assumed-role/TenkaCloud-Identity/<organization>`, and that role has no
  permission. If you move the service and this changes, the teams have to change what they trust.
- **Azure.** Make the service principal a contributor of one resource group that is only for the
  competition, never of the subscription. Let the secret expire when the event ends.
- **Sakura Cloud.** Create the key in an account that is only for the competition. Resources there
  cannot be marked with their owner.

Deleting a connection in TenkaCloud does not end a key of Azure or Sakura Cloud. The competitor has to.

## Sign-in

| Organization | Organizers | Participants |
| --- | --- | --- |
| With keys | Organizer key | Login key of the team |
| With an identity provider | Only invited people | Only invited people. With `--participants-with-keys`, the team's key instead |

A key holds 32 random bytes, and each address may try 10 wrong ones per minute. **The remaining risk is a
leaked key**, for example one that was pasted into an AI tool: whoever has it is a member of the team.

- Regenerate the team's key. All its sessions end at once.
- Give AI agents the team's agent key where the event has divisions. Nobody signs in as a person with it.
- Use an identity provider for companies. Then one person can be removed alone.

With keys, organizers cannot see who is signed in, remove one person or limit how many people use a key.

## When something leaks or ends

| What happened | What to do | What goes on for a while |
| --- | --- | --- |
| A team's key leaked | Regenerate it in the event | AWS credentials that were already issued, until they end |
| The organizer key leaked | `tenkacloud reset aws` or `tenkacloud reset cloudflare` | Nothing |
| The AWS access key leaked | Disable it in IAM, deploy with a new one | Sessions of 15 minutes that were already issued |
| The database token leaked | Invalidate all tokens, deploy with a new one | Tokens of a Turso group, which are invalidated separately |
| A competitor leaves | Tear the event down first, then delete the role or the pool | Without the teardown the environments stay |

Records:

- What organizers did: the history of the organization, its latest 10,000 entries. A person
  is named by an ID there.
- What the operator did: `tenkacloud cloud history`.
- What happened in AWS: CloudTrail of the competitor's account. Session names begin with
  `tenkacloud-host-` for deployments, and with `tc-` for participants and disruptions.
- The log of the service: 30 days on AWS Lambda, 90 days with the templates for ECS and Azure.

## Never

- Use the operator's account as a competitor account in an event with other people.
- Register an account with production or company data as a competitor account.
- Give the service's identity a permission that its template does not have.
- Put a key or token into command arguments, a repository or a chat.

## Known limits

1. Except on Workers, each process counts wrong attempts by itself. Three of them allow three times as many.
2. `cloud serve` does not know how it was started before. It does not notice that `--require-identity`
   is missing now, or that `--aws-account` changed while environments still exist. Tear them down first.
3. The client's address is the last entry of `X-Forwarded-For`. Behind a second proxy or CDN everybody
   has the address of that one.
4. Problems written in Bicep need the `bicep` command where the service runs or is deployed from. The
   container image does not have it.
5. Problems that use Docker cannot be played on any shared service. Use a local host.

## What has been tested

| Where | Tested | Not tested |
| --- | --- | --- |
| AWS Lambda | `make deploy`, sign-in as an organizer and `make destroy` in a real account with Turso. An event of one team with two problems in a real account. A whole event against an imitation of AWS | The links that create the role, one stack for a whole organization in AWS, the bill and the delay of the alarm in a real account |
| Workers | A whole event in Cloudflare's local runtime, with its D1 and with a libSQL server | Real Cloudflare, with either database, and its free plan |
| `cloud serve` | A whole event, 100 people at once, start and stop in a container | Behind a real load balancer |
| Templates for ECS, Google Cloud, Azure and a server | Their syntax: `cfn-lint`, `terraform validate`, `bicep build`, `systemd-analyze verify` | Applying them |
| Sakura Cloud AppRun | Nothing. Only its documentation was read | Everything |

Rehearse one event from its creation to its teardown before you invite participants.
