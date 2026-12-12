package main

import (
	"encoding/json"
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestReadOnlyExerciseLogs(t *testing.T) {
	for _, tc := range []struct{ kind, action, stream, response, expected string }{
		{"log-groups", "DescribeLogGroups", "", `{"logGroups":[{"logGroupName":"/tenkacloud/keep-it-cold-other"},{"logGroupName":"/tenkacloud/keep-it-cold","storedBytes":5,"logGroupClass":"STANDARD"}],"nextToken":"private"}`, `{"logGroups":[{"logGroupName":"/tenkacloud/keep-it-cold","logGroupClass":"STANDARD","storedBytes":5}]}`},
		{"log-streams", "DescribeLogStreams", "", `{"logStreams":[{"logStreamName":"private"},{"logStreamName":"app.log","creationTime":2,"lastEventTimestamp":4}]}`, `{"logStreams":[{"logStreamName":"app.log","creationTime":2,"lastEventTimestamp":4}]}`},
		{"log-app", "GetLogEvents", "app.log", `{"events":[{"message":"4 C","timestamp":2,"ingestionTime":4}],"nextForwardToken":"private"}`, `{"events":[{"timestamp":2,"ingestionTime":4,"message":"4 C"}]}`},
		{"log-changes", "GetLogEvents", "aws-changes.log", `{"events":[]}`, `{"events":[]}`},
	} {
		t.Run(tc.kind, func(t *testing.T) {
			client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
				if r.URL.String() != "http://127.0.0.1:4566/" || r.Method != "POST" || r.Header.Get("X-Simulator-Service") != "logs" || r.Header.Get("X-Simulator-Region") != "ap-northeast-1" || r.Header.Get("X-Amz-Target") != "Logs_20140328."+tc.action || r.Header.Get("X-Simulator-Token") != "fixture" {
					t.Fatal("unexpected Logs request")
				}
				var q struct {
					LogGroupName, LogGroupNamePrefix, LogStreamName string
					Limit                                           int
					StartFromHead                                   bool
				}
				if json.NewDecoder(r.Body).Decode(&q) != nil || q.LogGroupName+q.LogGroupNamePrefix != "/tenkacloud/keep-it-cold" || q.LogStreamName != tc.stream || q.StartFromHead || (tc.stream != "" && q.Limit != 100) {
					t.Fatal("unexpected log scope")
				}
				return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(tc.response))}, nil
			})}
			status, data, err := perform(operation{Kind: tc.kind}, client, "fixture")
			if status != 200 || err != nil || string(data) != tc.expected {
				t.Fatalf("expected only the exercise data: %d %s %v", status, data, err)
			}
		})
	}
}

func TestExerciseLogsRejectOtherSelectorsAndFailClosed(t *testing.T) {
	for _, s := range []string{`{"kind":"log-app","source":"data"}`, `{"kind":"log-changes","revision":"r1"}`, `{"kind":"log-groups","logGroupName":"other"}`, `{"kind":"put-log-events"}`} {
		result := replyFor(strings.NewReader(s), nil, func() (string, error) { t.Fatal("unexpected authentication attempt"); return "", nil })
		if result.Status != 400 {
			t.Fatal(result.Status)
		}
	}
	for _, response := range []string{`{}`, `{"events":null}`, strings.Repeat("x", 128<<10)} {
		client := &http.Client{Transport: tripFunc(func(*http.Request) (*http.Response, error) {
			return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(response))}, nil
		})}
		status, data, err := perform(operation{Kind: "log-app"}, client, "fixture")
		if status != 502 || err == nil || data != nil {
			t.Fatal("invalid events must not appear as an empty stream")
		}
	}
}
