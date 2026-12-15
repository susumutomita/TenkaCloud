package main

import (
	"encoding/json"
	"io"
	"net/http"
	"os"
	"strings"
	"testing"
)

func TestDeviceSetpointDoesNotReadLambda(t *testing.T) {
	calls := 0
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		calls++
		if r.URL.Host != "127.0.0.1:4566" || r.URL.Path != "/" ||
			r.Method != http.MethodPost || r.Header.Get("X-Amz-Target") != "AmazonSSM.GetParameters" ||
			r.Header.Get("X-Simulator-Token") != "fixture" {
			t.Fatal("unexpected setpoint read scope")
		}
		b := `{"Parameters":[{"Name":"` + setpointName + `","Value":"4"},{"Name":"` + modeName + `","Value":"maintenance"}]}`
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(b))}, nil
	})}
	required := replyFor(strings.NewReader(`{"kind":"device-setpoint"}`), client, func() (string, error) { return "fixture", nil })
	if required.Status != 200 || string(required.Body) != `{"Setpoint":"4"}` || calls != 1 {
		t.Fatalf("got %d, %s, %d calls", required.Status, required.Body, calls)
	}
	blocked := replyFor(strings.NewReader(`{"kind":"device-setpoint","source":"not allowed"}`), client, func() (string, error) {
		t.Fatal("unexpected authorization lookup")
		return "", nil
	})
	if blocked.Status != 400 {
		t.Fatalf("unexpected status: %d", blocked.Status)
	}
}

func TestRecoverySnapshotUsesOnlyPinnedReadOperations(t *testing.T) {
	source, err := os.ReadFile("seed/controller.py")
	if err != nil {
		t.Fatal(err)
	}
	calls := 0
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		calls++
		if r.URL.Host != "127.0.0.1:4566" || r.Header.Get("X-Simulator-Token") != "fixture" {
			t.Fatal("unexpected request scope")
		}
		var body []byte
		if calls == 2 {
			if r.Method != "POST" || r.URL.Path != "/" || r.Header.Get("X-Amz-Target") != "AmazonSSM.GetParameters" {
				t.Fatal("unexpected SSM operation")
			}
			data, _ := io.ReadAll(r.Body)
			if string(data) != `{"Names":["/tc-keep-it-cold-defense-browser/setpoint","/tc-keep-it-cold-defense-browser/operations-mode"]}` {
				t.Fatalf("unexpected params: %s", data)
			}
			body = []byte(`{"Parameters":[{"Name":"/tc-keep-it-cold-defense-browser/setpoint","Value":"4"},{"Name":"/tc-keep-it-cold-defense-browser/operations-mode","Value":"maintenance"}]}`)
		} else {
			if r.Method != "GET" || r.URL.Path != sourcePath {
				t.Fatal("unexpected Lambda operation")
			}
			body, _ = json.Marshal(savedSource{Revision: "rev-1", Source: string(source)})
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(string(body)))}, nil
	})}
	status, body, err := perform(operation{Kind: "recovery-snapshot"}, client, "fixture")
	if status != 200 || err != nil || calls != 3 || !strings.Contains(string(body), `"Mode":"maintenance"`) || strings.Contains(string(body), "fixture") {
		t.Fatalf("status %d calls %d err %v", status, calls, err)
	}
	rejected := replyFor(strings.NewReader(`{"kind":"recovery-snapshot","source":"anything"}`), client, func() (string, error) { t.Fatal("auth lookup for malformed request"); return "", nil })
	if rejected.Status != 400 {
		t.Fatal("bad request accepted")
	}
}
