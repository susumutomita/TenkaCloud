package main

import (
	"bytes"
	"encoding/json"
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

func TestDeployAcceptsAnyBoundedSourceForTheCurrentRevision(t *testing.T) {
	initial, err := os.ReadFile("seed/controller.py")
	if err != nil {
		t.Fatal(err)
	}
	for _, s := range []string{
		string(initial),
		strings.TrimRight(string(initial), "\n"),
		"def handler(event, context):\n    return {\"ok\": True}\n",
		"def handler(:\n",
		strings.Repeat("#", maxSource),
	} {
		method, path, body, err := operationRequest(operation{Kind: "replace-source", Revision: "r-1", Source: s})
		var sent struct{ Source, RevisionId string }
		if err != nil || method != "PUT" || path != sourcePath || json.Unmarshal(body, &sent) != nil ||
			sent.Source != s || sent.RevisionId != "r-1" {
			t.Fatal("the exact source and revision must reach the function")
		}
	}
	for _, o := range []operation{
		{Kind: "replace-source", Revision: "r-1", Source: strings.Repeat("#", maxSource+1)},
		{Kind: "replace-source", Revision: "r-1", Source: " \n"},
		{Kind: "replace-source", Revision: "r-1", Source: "# \xff"},
		{Kind: "replace-source", Source: string(initial)},
		{Kind: "replace-source", Revision: "?q=1", Source: string(initial)},
		{Kind: "source", Source: "unneeded"},
		{Kind: "invoke"},
	} {
		if _, _, _, err := operationRequest(o); err == nil {
			t.Fatalf("unbounded operation %s", o.Kind)
		}
	}
}

func TestOperationCarriesAFullyEscapedSource(t *testing.T) {
	source := strings.Repeat("\x01", maxSource)
	data, err := json.Marshal(operation{Kind: "replace-source", Revision: strings.Repeat("r", 128), Source: source})
	if err != nil {
		t.Fatal(err)
	}
	if o, err := decodeOperation(bytes.NewReader(data)); err != nil || o.Source != source {
		t.Fatalf("a source within the limit was refused at %d bytes: %v", len(data), err)
	}
	if _, err := decodeOperation(strings.NewReader("{\"kind\":\"replace-source\",\"revision\":\"r\",\"source\":\"\xff\"}")); err == nil {
		t.Fatal("broken UTF-8 must not be saved as different code")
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
