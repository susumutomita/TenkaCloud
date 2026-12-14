package main

import (
	"bytes"
	"io"
	"net/http"
	"os"
	"strings"
	"testing"
)

type tripFunc func(*http.Request) (*http.Response, error)

func (f tripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestDispatchAndIsolation(t *testing.T) {
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		if r.URL.Scheme != "http" || r.URL.Host != "127.0.0.1:4566" || r.URL.Path != functions ||
			r.Header.Get("X-Simulator-Token") != "fixture" {
			t.Fatal("unexpected guest request")
		}
		list := `{"Functions":[{"FunctionName":"other","Description":"hidden"},{"FunctionName":"keep-it-cold-controller"}]}`
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(list))}, nil
	})}
	status, body, err := perform(operation{Kind: "list"}, client, "fixture")
	if err != nil || status != 200 || string(body) != `{"Functions":[{"FunctionName":"keep-it-cold-controller"}]}` {
		t.Fatalf("bad scope: %d, %s, %v", status, body, err)
	}
}

func TestDeployRequiresPinnedSourceAndRevision(t *testing.T) {
	initial, err := os.ReadFile("seed/controller.py")
	if err != nil {
		t.Fatal(err)
	}
	repaired := strings.Replace(string(initial), "    # query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))\n", "    query = (\"SELECT name, quantity FROM stock WHERE name = ?\", (name,))\n", 1)
	for _, s := range []string{string(initial), repaired} {
		method, path, body, err := operationRequest(operation{Kind: "replace-source", Revision: "r-1", Source: s})
		if err != nil || method != "PUT" || path != sourcePath || !bytes.Contains(body, []byte(`"RevisionId":"r-1"`)) {
			t.Fatal("valid revision did not map")
		}
	}
	for _, o := range []operation{
		{Kind: "replace-source", Revision: "r-1", Source: repaired + "\n"},
		{Kind: "replace-source", Source: repaired},
		{Kind: "replace-source", Revision: "?q=1", Source: repaired},
		{Kind: "source", Source: "unneeded"},
		{Kind: "invoke"},
	} {
		if _, _, _, err := operationRequest(o); err == nil {
			t.Fatalf("unbounded operation %s", o.Kind)
		}
	}
}

func TestOperationInputBounds(t *testing.T) {
	for _, s := range []string{`{"kind":"source","path":"/any"}`, `{"kind":"source"} {}`, strings.Repeat("x", maxMessage+1)} {
		if _, err := decodeOperation(strings.NewReader(s)); err == nil {
			t.Fatal("invalid input accepted")
		}
	}
	o, err := decodeOperation(strings.NewReader(`{"kind":"configuration"}`))
	if err != nil || o.Kind != "configuration" {
		t.Fatal("valid input rejected")
	}
}

func TestMailboxRespondsWithoutReadingTokenForUnknownOperation(t *testing.T) {
	dir := t.TempDir()
	root, err := os.OpenRoot(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	name := "console-request-1.json"
	if err := root.WriteFile(name, []byte(`{"kind":"invoke"}`), 0600); err != nil {
		t.Fatal(err)
	}
	client := &http.Client{Transport: tripFunc(func(*http.Request) (*http.Response, error) {
		t.Fatal("unknown operation attempted network request")
		return nil, nil
	})}
	if err := answerFile(root, name, 1, client, func() (string, error) {
		t.Fatal("unknown operation attempted auth lookup")
		return "", nil
	}); err != nil {
		t.Fatal(err)
	}
	if _, err := root.Stat(name); !os.IsNotExist(err) {
		t.Fatal("request not consumed")
	}
	msg, err := root.ReadFile("console-reply-1.json")
	if err != nil || !bytes.Contains(msg, []byte(`"status":400`)) {
		t.Fatalf("invalid reply: %s %v", msg, err)
	}
}
