#!/bin/sh
set -eu
umask 077
export AWS_ACCESS_KEY_ID=TCSIMOPERATOR
AWS_SECRET_ACCESS_KEY=$(cat /home/simhost/server-token)
export AWS_SECRET_ACCESS_KEY
export AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true
export AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null AWS_PAGER='' AWS_MAX_ATTEMPTS=1
role=fridge-repair
cli() { /usr/bin/aws --endpoint-url http://127.0.0.1:4566 "$@"; }
arn=$(cli iam create-role --role-name "$role" --assume-role-policy-document '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"AWS":"arn:aws:iam::999999999999:root"},"Action":"sts:AssumeRole"}]}' --query Role.Arn --output text)
cli iam put-role-policy --role-name "$role" --policy-name fridge-sample --policy-document '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["ssm:GetParameter","ssm:PutParameter"],"Resource":["arn:aws:ssm:us-east-1:000000000000:parameter/tc-keep-it-cold-defense-browser/setpoint","arn:aws:ssm:us-east-1:000000000000:parameter/tc-keep-it-cold-defense-browser/operations-mode"]},{"Effect":"Allow","Action":["lambda:GetFunctionConfiguration","lambda:UpdateFunctionCode"],"Resource":"arn:aws:lambda:us-east-1:000000000000:function:keep-it-cold-controller"},{"Effect":"Allow","Action":"iam:GetRole","Resource":"arn:aws:iam::000000000000:role/executor"},{"Effect":"Allow","Action":["s3:GetBucketPublicAccessBlock","s3:PutBucketPublicAccessBlock"],"Resource":"arn:aws:s3:::tc-keep-it-cold-defense-browser-retained"},{"Effect":"Allow","Action":"s3:GetObject","Resource":"arn:aws:s3:::tc-keep-it-cold-defense-browser-retained/incident-report.txt"},{"Effect":"Allow","Action":["iam:ListAccessKeys","iam:UpdateAccessKey"],"Resource":"arn:aws:iam::000000000000:user/tc-keep-it-cold-operations"},{"Effect":"Allow","Action":"cloudtrail:LookupEvents","Resource":"*"}]}'
credentials=$(cli sts assume-role --role-arn "$arn" --role-session-name fridge-practice --duration-seconds 900 --query 'Credentials.[AccessKeyId,SecretAccessKey,SessionToken]' --output text)
# Separate opaque values in AWS CLI's fixed tab-delimited text output.
IFS="$(printf '\t')" read -r key secret token <<END_CREDENTIALS
$credentials
END_CREDENTIALS
test -n "$key" && test -n "$secret" && test -n "$token"
printf '[default]\naws_access_key_id = %s\naws_secret_access_key = %s\naws_session_token = %s\n' "$key" "$secret" "$token" >/home/simhost/practice-cli-credentials
