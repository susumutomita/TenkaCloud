import { createHash } from "node:crypto";

// Shell the browser journey types into the participant's terminal. It uses the
// ordinary aws command and its defaults: no option that a participant would have
// to know about, so a Simulator that refuses the real CLI fails here.
export const shellScript = (script, marker) =>
  "set -eu\nexport AWS_EC2_METADATA_DISABLED=true AWS_MAX_ATTEMPTS=1 AWS_PAGER=''\n" +
  'a() { aws --endpoint-url http://127.0.0.1:4566 "$@"; }\n' + script + "\nprintf '\\n" + marker + "\\n'\n";

export const cliState = [
  "bucket=tc-keep-it-cold-defense-browser-retained",
  "owner=tc-keep-it-cold-operations",
  "ssm=/tc-keep-it-cold-defense-browser",
  's3flags() { a s3api get-public-access-block --bucket "$bucket" --query "PublicAccessBlockConfiguration.[BlockPublicAcls,IgnorePublicAcls,BlockPublicPolicy,RestrictPublicBuckets]" --output text | tr "\\t" " "; }',
  'changes() { a cloudtrail lookup-events --lookup-attributes AttributeKey=ReadOnly,AttributeValue=false --query "Events[].[EventId]" --output text; }',
  'keylist() { a iam list-access-keys --user-name "$owner" --query "AccessKeyMetadata[].[AccessKeyId,Status]" --output text; }',
].join("\n") + "\n";

// The console and the CLI read one history: the same events in the same order.
export const sameHistory = (eventIds) =>
  cliState + 'test "$(changes | sha256sum | cut -d" " -f1)" = ' + createHash("sha256").update(eventIds.join("\n") + "\n").digest("hex");

// S3 and IAM are weakened and restored, so a write that is accepted but not
// stored cannot pass on the state that the console left behind. The read-back
// that follows in the journey checks the restored state.
export const defenseWrites = (incidentKey) => [
  ["S3_WRITE_OK", [
    'block() { a s3api put-public-access-block --bucket "$bucket" --public-access-block-configuration "BlockPublicAcls=$1,IgnorePublicAcls=true,BlockPublicPolicy=true,RestrictPublicBuckets=true"; }',
    "block false",
    'test "$(s3flags)" = "False True True True"',
    "block true",
  ]],
  ["IAM_WRITE_OK", [
    "incident=" + incidentKey,
    'mark() { a iam update-access-key --user-name "$owner" --access-key-id "$incident" --status "$1"; }',
    'status() { keylist | awk -v id="$incident" \'$1==id {print $2}\'; }',
    "mark Active",
    'test "$(status)" = Active',
    "mark Inactive",
  ]],
  ["LAMBDA_WRITE_OK", [
    "controller=keep-it-cold-controller",
    'saved() { a lambda get-function-configuration --function-name "$controller" --query CodeSha256 --output text; }',
    "before=$(saved)",
    "rm -f /tmp/e2e-code.zip",
    "zip -qj /tmp/e2e-code.zip app/index.py",
    'sent=$(a lambda update-function-code --function-name "$controller" --zip-file fileb:///tmp/e2e-code.zip --query CodeSha256 --output text)',
    'test -n "$sent" && test "$sent" != "$before" || exit 1',
    'test "$(saved)" = "$sent"',
  ]],
].map(([marker, lines]) => ({ marker, script: cliState + lines.join("\n") }));
