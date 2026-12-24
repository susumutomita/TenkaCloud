package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"os"
	"regexp"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/consolesession"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
)

const (
	endpoint     = "http://127.0.0.1:4566"
	functionName = "keep-it-cold-controller"
	functions    = "/2015-03-31/functions"
	sourcePath   = "/_simulator/v1/lambda/" + functionName + "/source"
	maxSource    = 16 << 10
	// JSON may escape one source byte as six. The decoded source is bounded separately.
	maxMessage  = 6*maxSource + 1<<10
	maxResponse = 128 << 10
)

var revision = regexp.MustCompile("^[A-Za-z0-9_-]{1,128}$")
var errOperation = errors.New("unsupported practice operation")

type operation struct {
	Kind     string              `json:"kind"`
	Revision string              `json:"revision,omitempty"`
	Source   string              `json:"source,omitempty"`
	IAM      *iamAccessOperation `json:"iam,omitempty"`
	Block    *publicAccessBlock  `json:"block,omitempty"`
}

func operationRequest(o operation) (string, string, []byte, error) {
	if _, ok, err := iamAccessQuery(o); ok {
		return http.MethodPost, "/", nil, err
	}
	if method, path, body, ok, err := storageRequest(o); ok {
		return method, path, body, err
	}
	if o.Block != nil {
		return "", "", nil, errOperation
	}
	switch o.Kind {
	case "log-groups", "log-streams", "log-app", "log-changes", "log-trail", "trail-events":
		if o.Revision != "" || o.Source != "" {
			return "", "", nil, errOperation
		}
		return http.MethodPost, "/", nil, nil
	case "list", "configuration", "source", "recovery-snapshot", "device-setpoint", "defense-readback", "evidence-snapshot":
		if o.Revision != "" || o.Source != "" {
			return "", "", nil, errOperation
		}
		switch o.Kind {
		case "list":
			return http.MethodGet, functions, nil, nil
		case "configuration":
			return http.MethodGet, functions + "/" + functionName + "/configuration", nil, nil
		default:
			return http.MethodGet, sourcePath, nil, nil
		}
	case "replace-source":
		// Saving code and grading it are separate steps. Like Lambda, accept any
		// source of the supported format, including code that will not work.
		if !validSource(o.Source) || !revision.MatchString(o.Revision) {
			return "", "", nil, errOperation
		}
		body, err := json.Marshal(map[string]string{"Source": o.Source, "RevisionId": o.Revision})
		return http.MethodPut, sourcePath, body, err
	default:
		return "", "", nil, errOperation
	}
}

func validSource(source string) bool {
	return len(source) <= maxSource && utf8.ValidString(source) && strings.TrimSpace(source) != ""
}

func decodeOperation(reader io.Reader) (operation, error) {
	data, err := io.ReadAll(io.LimitReader(reader, maxMessage+1))
	// The decoder would replace broken UTF-8, and so save code nobody wrote.
	if err != nil || len(data) > maxMessage || !utf8.Valid(data) {
		return operation{}, errOperation
	}
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	var o operation
	if err := dec.Decode(&o); err != nil {
		return operation{}, errOperation
	}
	if err := dec.Decode(new(any)); err != io.EOF {
		return operation{}, errOperation
	}
	return o, nil
}

func allowOnlyPracticeFunction(data []byte) ([]byte, error) {
	var list struct{ Functions []json.RawMessage }
	if err := json.Unmarshal(data, &list); err != nil {
		return nil, err
	}
	out := struct{ Functions []json.RawMessage }{Functions: []json.RawMessage{}}
	for _, row := range list.Functions {
		var item struct{ FunctionName string }
		if err := json.Unmarshal(row, &item); err != nil {
			return nil, err
		}
		if item.FunctionName == functionName {
			out.Functions = append(out.Functions, row)
		}
	}
	return json.Marshal(out)
}

func perform(o operation, client *http.Client, token string) (int, []byte, error) {
	if query, ok, err := iamAccessQuery(o); ok {
		if err != nil {
			return 400, nil, err
		}
		return performIAMAccess(client, token, query)
	}
	if method, path, body, ok, err := storageRequest(o); ok {
		if err != nil {
			return 400, nil, err
		}
		return performStorage(o, client, token, method, path, body)
	}
	if o.Kind == "defense-readback" {
		if _, _, _, err := operationRequest(o); err != nil {
			return 400, nil, err
		}
		return defenseReadback(client, token)
	}
	if o.Kind == "evidence-snapshot" {
		if _, _, _, err := operationRequest(o); err != nil {
			return 400, nil, err
		}
		return evidenceSnapshot(client, token, "")
	}
	if o.Kind == "device-setpoint" {
		if _, _, _, err := operationRequest(o); err != nil {
			return 400, nil, err
		}
		return currentSetpoint(client, token)
	}
	if o.Kind == "recovery-snapshot" {
		if _, _, _, err := operationRequest(o); err != nil {
			return 400, nil, err
		}
		return recoverySnapshot(client, token)
	}
	method, path, body, err := operationRequest(o)
	if err != nil {
		return 400, nil, err
	}
	if method == http.MethodPost {
		page, err := (exerciselogs.Log{Client: client, Token: token}).Read(o.Kind)
		if err != nil {
			return 502, nil, err
		}
		return 200, page, nil
	}
	req, err := http.NewRequest(method, endpoint+path, bytes.NewReader(body))
	if err != nil {
		return 500, nil, err
	}
	req.Header.Set("X-Simulator-Token", token)
	req.Header.Set("X-Simulator-Service", "lambda")
	req.Header.Set("Content-Type", "application/json")
	res, err := client.Do(req)
	if err != nil {
		return 502, nil, errors.New("practice simulator unavailable")
	}
	defer res.Body.Close()
	data, err := io.ReadAll(io.LimitReader(res.Body, maxResponse+1))
	if err != nil || len(data) > maxResponse || !json.Valid(data) {
		return 502, nil, errors.New("invalid practice simulator response")
	}
	if o.Kind == "list" && res.StatusCode == 200 {
		data, err = allowOnlyPracticeFunction(data)
		if err != nil {
			return 502, nil, err
		}
	}
	if o.Kind == "replace-source" && res.StatusCode == 200 {
		var saved struct{ RevisionId string }
		// A trail without the revision is still true, so keep the event.
		_ = json.Unmarshal(data, &saved)
		change := exerciselogs.Change{Action: o.Kind, Revision: saved.RevisionId}
		if err := (exerciselogs.Log{Client: client, Token: token}).Record(change); err != nil {
			// The deployed revision has already changed. A retry would be misleading.
			_, _ = os.Stderr.WriteString("Lambda saved; exercise log delivery failed.\n")
		}
	}
	return res.StatusCode, data, nil
}

type reply struct {
	Status int             `json:"status"`
	Body   json.RawMessage `json:"body"`
}

func replyFor(reader io.Reader, client *http.Client, token func() (string, error)) reply {
	o, err := decodeOperation(reader)
	status := 400
	var value []byte
	if err == nil {
		if _, _, _, err = operationRequest(o); err == nil {
			var auth string
			auth, err = token()
			if err != nil {
				status = 503
			} else {
				status, value, err = perform(o, client, auth)
			}
		}
	}
	if err != nil {
		value = []byte(`{"message":"Practice operation was not accepted."}`)
	}
	return reply{status, value}
}

func main() {
	if len(os.Args) >= 2 && os.Args[1] == "--arm64-console-session" {
		if len(os.Args) != 3 || consolesession.Serve(os.Stdin, os.Stdout, os.Args[2]) != nil {
			os.Exit(1)
		}
		return
	}
	if len(os.Args) == 2 && os.Args[1] == "--arm64-practice-console" {
		credential := func() (string, error) {
			auth, err := os.ReadFile("/home/simhost/server-token")
			return strings.TrimSpace(string(auth)), err
		}
		if consolesession.ServePractice(os.Stdin, os.Stdout, credential) != nil {
			os.Exit(1)
		}
		return
	}
	client := &http.Client{
		Timeout:       4 * time.Second,
		Transport:     &http.Transport{DialContext: (&net.Dialer{Timeout: time.Second}).DialContext},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	if len(os.Args) >= 2 && os.Args[1] == "--read-arm64" {
		if len(os.Args) != 3 {
			os.Exit(2)
		}
		// This entrypoint is launched as the private Simulator OS user. It
		// refuses every mutating operation and does not take a URL or token.
		kind := os.Args[2]
		switch kind {
		case "device-setpoint", "recovery-snapshot", "defense-readback", "evidence-snapshot":
		default:
			os.Exit(2)
		}
		token := func() (string, error) {
			auth, err := os.ReadFile("/home/simhost/server-token")
			return strings.TrimSpace(string(auth)), err
		}
		if kind == "evidence-snapshot" {
			// Its logs live in the ARM64 edition's Region.
			auth, err := token()
			if err != nil {
				os.Exit(2)
			}
			status, body, _ := evidenceSnapshot(client, auth, exerciselogs.ARM64Region)
			_ = json.NewEncoder(os.Stdout).Encode(reply{status, body})
			return
		}
		operation, err := json.Marshal(operation{Kind: kind})
		if err != nil {
			os.Exit(2)
		}
		_ = json.NewEncoder(os.Stdout).Encode(replyFor(bytes.NewReader(operation), client, token))
		return
	}
	token := func() (string, error) {
		// Ephemeral legacy guest-only simulator token, never emitted or shared.
		auth, err := os.ReadFile("/tmp/keep-token")
		return strings.TrimSpace(string(auth)), err
	}
	if len(os.Args) == 2 && os.Args[1] == "--mailbox" {
		if err := serveMailbox("/mnt", client, token); err != nil {
			os.Exit(1)
		}
		return
	}
	if len(os.Args) != 1 {
		os.Exit(2)
	}
	_ = json.NewEncoder(os.Stdout).Encode(replyFor(os.Stdin, client, token))
}
