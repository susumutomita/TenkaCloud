package main

import (
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"strings"
	"testing"
)

func TestEvidenceSnapshotKeepsUnreadablePartsApart(t *testing.T) {
	const id = "SIMK0123456789ABCDEF"
	previous := readIncidentKeyID
	readIncidentKeyID = func() (string, error) { return id, nil }
	t.Cleanup(func() { readIncidentKeyID = previous })
	unavailable := ""
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		service := r.Header.Get("X-Simulator-Service")
		body := ""
		switch {
		case service == "s3" && r.Method == http.MethodGet:
			body = "<PublicAccessBlockConfiguration><BlockPublicAcls>false</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>"
		case service == "iam":
			raw, _ := io.ReadAll(r.Body)
			q, _ := url.ParseQuery(string(raw))
			if q.Get("Action") != "ListAccessKeys" || q.Get("UserName") != exerciseKeyOwner {
				t.Fatalf("unexpected IAM request: %s", raw)
			}
			body = "<ListAccessKeysResponse><ListAccessKeysResult><AccessKeyMetadata><member><AccessKeyId>" + id + "</AccessKeyId><Status>Active</Status></member></AccessKeyMetadata><IsTruncated>false</IsTruncated></ListAccessKeysResult></ListAccessKeysResponse>"
		case service == "logs":
			body = `{"events":[]}`
		case service == "lambda" && r.Method == http.MethodGet:
			body = `{"RevisionId":"r1","Source":"def handler(event, context): pass\n"}`
		case r.Header.Get("X-Amz-Target") == "AmazonSSM.GetParameters":
			service = "ssm"
			body = `{"Parameters":[{"Name":"` + setpointName + `","Value":"70"},{"Name":"` + modeName + `","Value":"maintenance"}],"InvalidParameters":[]}`
		default:
			t.Fatalf("unexpected request: %s %s %s", service, r.Method, r.URL)
		}
		status := 200
		if service == unavailable {
			status = 503
		}
		return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	read := func() map[string]any {
		status, data, err := perform(operation{Kind: "evidence-snapshot"}, client, "fixture")
		var out map[string]any
		if status != 200 || err != nil || json.Unmarshal(data, &out) != nil {
			t.Fatalf("%d %s %v", status, data, err)
		}
		return out
	}
	complete := read()
	if complete["revision"] != "r1" || complete["setpoint"] != "70" || complete["reportedKeyId"] != id ||
		complete["publicAccessBlock"].(map[string]any)["BlockPublicAcls"] != false {
		t.Fatalf("unexpected evidence: %v", complete)
	}
	for service, fields := range map[string][]string{
		"s3": {"publicAccessBlock"}, "iam": {"accessKeys"}, "lambda": {"revision"}, "ssm": {"setpoint", "mode"},
		"logs": {"app", "changes", "trail"},
	} {
		unavailable = service
		partial := read()
		for _, field := range fields {
			if value, present := partial[field]; !present || value != nil {
				t.Fatalf("%s is unavailable, but %s is %v", service, field, value)
			}
		}
		if nulls := len(partial) - len(fields); nulls != countValues(partial) {
			t.Fatalf("%s hid other evidence: %v", service, partial)
		}
	}
}

func countValues(values map[string]any) int {
	n := 0
	for _, value := range values {
		if value != nil {
			n++
		}
	}
	return n
}
