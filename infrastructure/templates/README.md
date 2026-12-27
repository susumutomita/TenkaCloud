# Set up an AWS account for the competition

[`competitor-bootstrap.yaml`](./competitor-bootstrap.yaml) creates the role with which TenkaCloud puts
problems into a competitor's AWS account. Its owner deploys it once per account. Screens of released
versions link to this page and to the template, so neither moves.

Who may reach what is described in the [access design](../../docs/architecture/cloud-access.md). The
problems themselves are in [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge).

## 1. Register the account

The organizer opens **Cloud connections** and chooses **Add connection**, or **Bulk register AWS
accounts** for up to 100 accounts at once. Registering creates nothing in AWS. The console then shows
three values for the owner of the account:

| Parameter | Value |
| --- | --- |
| `TenkaCloudAccountId` | The 12-digit AWS account through which TenkaCloud enters |
| `ExternalId` | The secret of your organization, 16 characters or more |
| `RoleName` | The name of the role. Use it as shown, not the default of the template |

Keep the ExternalId out of repositories, tickets and command history. It stays the same for all accounts
of the organization. Add another account to see it again.

## 2. Create the role

### In a single account

1. Download the template. In CloudFormation of the competitor's account, choose **Upload a template
   file**.
2. Enter the three values and accept that a named IAM role is created. Use **one region only**: a role
   belongs to the whole account, whatever region the problems use.
3. Wait for `CREATE_COMPLETE` and tell the organizer.

### In many accounts with AWS Organizations

1. Use the management account or a delegated administrator, with all features and trusted access for
   CloudFormation StackSets turned on.

2. Create a StackSet with **service-managed permissions**, the same template and the same three values.
   Turn automatic deployment off, and select only accounts for the competition and one region.

3. Leave out accounts that already have the role from a stack of their own.

4. List the accounts where it succeeded, and register these with **Bulk register AWS accounts**:

   ```bash
   aws cloudformation list-stack-instances --stack-set-name <name> \
     --query "Summaries[?StackInstanceStatus.DetailedStatus=='SUCCEEDED'].Account" --output text
   ```

   A delegated administrator adds `--call-as DELEGATED_ADMIN`. Accounts that are registered already are
   counted as duplicates, and the others go on.

## 3. Verify

The organizer chooses **Verify**, or **Verify all**. If it fails, compare the role name, the account and
the ExternalId of the role with what the console shows.

Teams can have an account each, or share one. In a shared account they also share IAM and the quotas,
even in different regions.

## Try it in the account that runs TenkaCloud

To try problems alone, you can register the AWS account that runs TenkaCloud. Choose **Add connection**.
The console explains the risk, and **I understand, add it** accepts it. Bulk registration refuses this
account. The rest is the same as above.

**Never do this for an event with other people.** Another region does not separate permissions:

- A problem's server may be able to read the key of TenkaCloud and the token of its database. The usual
  policy for Session Manager, `AmazonSSMManagedInstanceCore`, can read all of Parameter Store in the
  account.
- Through the role, TenkaCloud itself can do whatever an administrator of the account can.

Afterwards tear the environments down and delete the stack of this template.

## What the role may do, and how to remove it

The role has `AdministratorAccess`, because each problem creates other resources. So use an account that
holds nothing else. Only the account of the operator can assume it, only with the ExternalId, and for one
hour at most. Do not give this policy to any other role of TenkaCloud.

To take the access back:

1. Tear down the environments of the problems first. Without the role TenkaCloud cannot delete them.
2. Delete the stack. For a StackSet, delete its instances **without retaining the stacks**, and check the
   result.

Deleting the account in the console or the StackSet alone leaves the role in place. Credentials that were
already issued stay valid until they end.
