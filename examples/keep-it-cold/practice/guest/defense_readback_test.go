package main

import (
	"fmt"
	"io"
	"net/http"
	"strings"
	"testing"
)

const blockedXML = `<PublicAccessBlockConfiguration><BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>`
const noBlockXML = `<Error><Code>NoSuchPublicAccessBlockConfiguration</Code></Error>`

func TestDefenseReadbackUsesNarrowNativeReadOperations(t *testing.T) {
	for _, tc := range []struct {
		name                             string
		s3Code                           int
		s3body, policyElement, truncated string
		blocked, active, wantErr         bool
	}{
		{"both-readbacks", 200, blockedXML, "", "false", true, false, false},
		{"still-open", 404, noBlockXML, "<member>" + exerciseGrant + "</member>", "false", false, true, false},
		{"missing-bucket", 404, `<Error><Code>NoSuchBucket</Code></Error>`, "", "false", false, false, true},
		{"unfinished-list", 200, blockedXML, "", "true", false, false, true},
		{"missing-list-state", 200, blockedXML, "", "", false, false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
				if r.URL.Host != "127.0.0.1:4566" || r.Header.Get("X-Simulator-Token") != "fixture" {
					t.Fatal("request escaped isolated simulator")
				}
				switch r.Header.Get("X-Simulator-Service") {
				case "s3":
					if r.Method != "GET" || r.URL.Path != "/"+exerciseBucket || r.URL.RawQuery != "publicAccessBlock" {
						t.Fatal("unexpected S3 operation")
					}
					return &http.Response{StatusCode: tc.s3Code, Body: io.NopCloser(strings.NewReader(tc.s3body))}, nil
				case "iam":
					data, _ := io.ReadAll(r.Body)
					if r.Method != "POST" || r.URL.Path != "/" || string(data) != "Action=ListRolePolicies&RoleName="+exerciseOpsRole+"&Version=2010-05-08" {
						t.Fatal("unexpected IAM operation")
					}
					flag := ""
					if tc.truncated != "" {
						flag = "<IsTruncated>" + tc.truncated + "</IsTruncated>"
					}
					xml := "<ListRolePoliciesResponse><ListRolePoliciesResult><PolicyNames>" + tc.policyElement + "</PolicyNames>" + flag + "</ListRolePoliciesResult></ListRolePoliciesResponse>"
					return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(xml))}, nil
				default:
					t.Fatal("unexpected service")
					return nil, nil
				}
			})}
			code, data, err := perform(operation{Kind: "defense-readback"}, client, "fixture")
			if tc.wantErr {
				if err == nil || code == 200 {
					t.Fatal("incomplete readback succeeded")
				}
				return
			}
			fmtProof := fmt.Sprintf(`{"storage":{"publicAccessBlocked":%t},"permissions":{"emergencyGrantActive":%t}}`, tc.blocked, tc.active)
			if code != 200 || err != nil || string(data) != fmtProof {
				t.Fatalf("status=%d data=%s err=%v", code, data, err)
			}
		})
	}
}
