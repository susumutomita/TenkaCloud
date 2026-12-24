package consolesession

import (
	"bytes"
	"encoding/json"
	"errors"
	"net/http"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
)

// ProvisionPracticeParticipant is called once by the trusted seeder, before the
// participant signs in. It never runs on a browser request or overwrites policy.
func ProvisionPracticeParticipant(client *http.Client, operatorToken string) error {
	errPolicy := errors.New("participant console policy initialization refused")
	if !localToken.MatchString(operatorToken) {
		return errPolicy
	}
	group, streams := exerciselogs.ConsolePolicyResources(exerciselogs.ARM64Region)
	type statement struct {
		Effect   string
		Action   string
		Resource any
	}
	policy := struct {
		Version   string
		Statement []statement
	}{
		Version: "2012-10-17",
		Statement: []statement{
			{Effect: "Allow", Action: "lambda:ListFunctions", Resource: "*"},
			{Effect: "Allow", Action: "lambda:GetFunctionConfiguration", Resource: practiceLambdaARN},
			{Effect: "Allow", Action: "lambda:GetFunction", Resource: practiceLambdaARN},
			{Effect: "Allow", Action: "lambda:UpdateFunctionCode", Resource: practiceLambdaARN},
			{Effect: "Allow", Action: "iam:ListRoles", Resource: "*"},
			{Effect: "Allow", Action: "iam:ListUsers", Resource: "*"},
			{Effect: "Allow", Action: "iam:ListAccessKeys", Resource: practiceIAMUserARN},
			{Effect: "Allow", Action: "iam:UpdateAccessKey", Resource: practiceIAMUserARN},
			{Effect: "Allow", Action: "s3:ListAllMyBuckets", Resource: "*"},
			{Effect: "Allow", Action: "s3:ListBucket", Resource: "arn:aws:s3:::" + practiceBucket},
			{Effect: "Allow", Action: "s3:GetObject", Resource: "arn:aws:s3:::" + practiceBucket + "/incident-report.txt"},
			{Effect: "Allow", Action: "s3:GetBucketPublicAccessBlock", Resource: "arn:aws:s3:::" + practiceBucket},
			{Effect: "Allow", Action: "s3:PutBucketPublicAccessBlock", Resource: "arn:aws:s3:::" + practiceBucket},
			// CloudTrail authorizes a lookup on "*" only. It reads events and
			// changes nothing.
			{Effect: "Allow", Action: "cloudtrail:LookupEvents", Resource: "*"},
			// The native DescribeLogGroups API authorizes the list operation on
			// "*". The per-attempt store is isolated; the helper filters its
			// response to the single exercise group. Event reads stay scoped.
			{Effect: "Allow", Action: "logs:DescribeLogGroups", Resource: "*"},
			{Effect: "Allow", Action: "logs:DescribeLogStreams", Resource: group},
			{Effect: "Allow", Action: "logs:GetLogEvents", Resource: streams},
		},
	}
	raw, err := json.Marshal(policy)
	if err != nil {
		return errPolicy
	}
	req, err := http.NewRequest(http.MethodPut, origin+"/_simulator/v1/iam/principals/"+practicePrincipal+"/policy", bytes.NewReader(raw))
	if err != nil {
		return errPolicy
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Simulator-Token", operatorToken)
	req.Header.Set("If-None-Match", "*")
	resp, err := client.Do(req)
	if err != nil {
		return errPolicy
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return errPolicy
	}
	return nil
}
