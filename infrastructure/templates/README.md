# Set up an AWS account for the competition

[`competitor-bootstrap.yaml`](./competitor-bootstrap.yaml) creates the role with which TenkaCloud puts
problems into a competitor's AWS account. Its owner deploys it once per account. Screens of released
versions link to this page and to the template, so neither moves.

Who may reach what is described in the [access design](../../docs/architecture/cloud-access.md). The
problems themselves are in [TenkaCloudChallenge](https://github.com/susumutomita/TenkaCloudChallenge).

## On a service in AWS

A service that `make deploy` created fills everything in for you.

### One account

1. Open **Cloud connections**, choose **Add connection**, enter the 12 digits of the account and choose
   **Next**.
2. Sign in to that account in the same browser, and choose **Open AWS**. CloudFormation opens with the
   template and all values. Tick the box about IAM and choose **Create stack**.
3. Go back to TenkaCloud. It asks AWS every 10 seconds and shows when the account is connected.

If somebody else owns the account, open **Somebody else owns this account**, copy the message and send it.

### Many accounts

Choose **Bulk register AWS accounts**, paste up to 100 account numbers, choose **Register** and then
**Next: create the roles**. There are two ways:

- **All at once with AWS Organizations.** Sign in to the management account of the organization, or to a
  delegated administrator, and choose **Open AWS**. All accounts are filled in. Enter the ID of the
  organization's root (`r-...`) or of the unit that holds the accounts (`ou-...`) in
  `OrganizationalUnit`. A delegated administrator also sets `SignedInTo` to `DELEGATED_ADMIN`. Only the
  accounts in the list get the role.

  - CloudFormation needs
    [trusted access](https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/stacksets-orgs-activate-trusted-access.html)
    to the organization, which an administrator of the management account activates once.
  - The management account itself gets nothing this way. Connect it on its own, if you need it.

- **With one link for everybody.** Send the same link to the owner of each account. Each opens it,
  signed in to their own account, and chooses **Create stack**.

To go on later, choose **Continue setup** in the list.

A link works for 30 days. It contains no password, but whoever opens it sees the ExternalId. Send it only
to the owners of the accounts.

## On any other server

Where TenkaCloud does not run in AWS, CloudFormation cannot read the template from it. The console shows
the same steps, with the template to save and the values to copy:

1. Save the template. In CloudFormation of the competitor's account choose **Upload a template file**.

2. Enter the values as the console shows them:

   | Field | Value |
   | --- | --- |
   | Stack name | `tenkacloud-competitor`, or any other |
   | `TenkaCloudAccountId` | The 12-digit AWS account through which TenkaCloud enters |
   | `ExternalId` | The secret of your organization, 16 characters or more |
   | `RoleName` | The name of the role |

3. Accept that a named IAM role is created. Use **one region only**: a role belongs to the whole account,
   whatever region the problems use.

For many accounts create a StackSet with **service-managed permissions**, the same template and the same
values, in the management account. Turn automatic deployment off, and select only the accounts for the
competition and one region.

Keep the ExternalId out of repositories, tickets and command history. It is the same for all accounts of
the organization.

## If an account does not connect

- The stack `tenkacloud-competitor` has to be in the state `CREATE_COMPLETE`, in the account that you
  added. The number is at the top right of the AWS console.
- If AWS says that the role exists already, delete the older stack that made it, and create the new one.
- A new role can take a minute until AWS accepts it. TenkaCloud keeps asking while the page with the
  steps is open. **Continue setup** opens it again.
- If the role has another name, delete the account in the console and add it again. The name is under
  **Advanced settings**.

Teams can have an account each, or share one. In a shared account they also share IAM and the quotas,
even in different regions.

## Try it in the account that runs TenkaCloud

To try problems alone, you can register the AWS account that runs TenkaCloud. Choose **Add connection**.
The console explains the risk, and **I understand, add it** accepts it. Bulk registration refuses this
account. The rest is the same as for any other account.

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
