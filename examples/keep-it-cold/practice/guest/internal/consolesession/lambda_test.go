package consolesession

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"os"
	"strings"
	"testing"
)

const originalID = "11111111111111111111111111111111"
const updatedID = "22222222222222222222222222222222"

type lambdaFixture struct {
	s                            *Session
	source, revision             string
	conflict, loseWrite, expired bool
	reads, writes                int
}

func newLambdaFixture(t *testing.T) *lambdaFixture {
	t.Helper()
	starter, err := os.ReadFile("../../seed/controller.py")
	if err != nil {
		t.Fatal(err)
	}
	f := &lambdaFixture{source: string(starter), revision: originalID}
	f.s, err = newSession(roundTrip(func(req *http.Request) (*http.Response, error) {
		if req.URL.Scheme != "http" || req.URL.Host != "127.0.0.1:4566" ||
			req.Header.Get("X-Simulator-Token") != "" || req.Header.Get("X-Simulator-Principal") != "" ||
			req.Header.Get("Authorization") != "" {
			t.Fatal("Lambda escaped the local participant session")
		}
		res := &http.Response{StatusCode: 200, Header: make(http.Header), Request: req}
		var payload any
		row := map[string]any{
			"FunctionName": practiceFunction, "FunctionArn": practiceLambdaARN, "RevisionId": f.revision,
			"Handler": "index.handler", "Runtime": "python3.12", "Role": "arn:aws:iam::000000000000:role/executor",
			"MemorySize": 128, "Timeout": 30, "LastModified": "2026-12-12T03:04:05.900+0000",
			"Environment": map[string]string{"unused": "not-for-the-bridge"},
		}
		if req.URL.Path != login {
			if _, err := req.Cookie("native_session"); err != nil {
				t.Fatal("participant cookie missing")
			}
		}
		if req.URL.Path != login && req.URL.Path != accounts {
			if req.Header.Get("X-Simulator-Region") != "us-east-1" || req.Header.Get("Content-Type") != "application/json" {
				t.Fatal("wrong Lambda request scope")
			}
			if req.URL.Path == lambdaSourcePath {
				if req.Header.Get("X-Simulator-Service") != "" {
					t.Fatal("source operation must use the native editor route")
				}
			} else if req.Header.Get("X-Simulator-Service") != "lambda" {
				t.Fatal("missing Lambda service selector")
			}
		}
		switch req.Method + " " + req.URL.RequestURI() {
		case "POST " + login:
			res.StatusCode = 303
			res.Header.Set("Location", "/_simulator/console/")
			res.Header.Set("Set-Cookie", "native_session=fixture; Path=/; HttpOnly")
		case "GET " + accounts:
			if f.expired {
				res.StatusCode = 401
			}
			payload = map[string]any{"principal": practicePrincipal, "identitySelection": false}
		case "GET " + lambdaCollection:
			payload = map[string]any{"Functions": []any{map[string]string{"FunctionName": "not-for-the-bridge"}, row}}
		case "GET " + lambdaConfigPath:
			payload = row
		case "GET " + lambdaSourcePath:
			f.reads++
			row["Source"], row["Path"] = f.source, "index.py"
			payload = row
		case "PUT " + lambdaSourcePath:
			f.writes++
			var change map[string]string
			d := json.NewDecoder(req.Body)
			if d.Decode(&change) != nil || d.Decode(new(any)) != io.EOF || len(change) != 2 ||
				change["RevisionId"] != f.revision || lambdaDigest(change["Source"]) != lambdaRepairSHA {
				t.Fatal("unexpected Lambda deployment")
			}
			if f.conflict {
				res.StatusCode = 412
				payload = map[string]string{"message": "not-for-the-bridge"}
				break
			}
			row["Source"], row["RevisionId"], row["Path"] = change["Source"], updatedID, "index.py"
			payload = row
			if !f.loseWrite {
				f.source, f.revision = change["Source"], updatedID
			}
		default:
			t.Fatal("unexpected API call", req.Method, req.URL.RequestURI())
		}
		data, err := json.Marshal(payload)
		if err != nil {
			t.Fatal(err)
		}
		res.Body = io.NopCloser(strings.NewReader(string(data)))
		return res, nil
	}))
	if err != nil {
		t.Fatal(err)
	}
	if result := f.s.practiceLambda(t.Context(), "lambda-repair", originalID); result != nil {
		t.Fatal("unauthenticated editor")
	}
	if err := f.s.SignIn(context.Background(), practicePrincipal, strings.Repeat("p", 32)); err != nil {
		t.Fatal(err)
	}
	return f
}

func TestPracticeLambdaEditorPersistsPinnedRepair(t *testing.T) {
	f := newLambdaFixture(t)
	for _, action := range []string{"lambda-list", "lambda-configuration", "lambda-source"} {
		result := f.s.practiceLambda(t.Context(), action, "")
		raw, _ := json.Marshal(result)
		if result == nil || result.Status != 200 || !strings.Contains(string(raw), originalID) ||
			strings.Contains(string(raw), "not-for-the-bridge") || strings.Contains(string(raw), "Environment") ||
			strings.Contains(string(raw), `"Source":`) != (action == "lambda-source") {
			t.Fatal("unexpected Lambda projection for", action)
		}
	}
	saved := f.s.practiceLambda(t.Context(), "lambda-repair", originalID)
	if saved == nil || saved.Status != 200 || f.reads != 3 || f.writes != 1 ||
		f.revision != updatedID || lambdaDigest(f.source) != lambdaRepairSHA {
		t.Fatal("deployment did not persist or was not read back")
	}
	if v, ok := saved.Data.(lambdaView); !ok || v.Source != f.source || v.RevisionId != updatedID {
		t.Fatal("editor did not receive the persisted source and revision")
	}
	for _, id := range []string{originalID, updatedID} {
		if again := f.s.practiceLambda(t.Context(), "lambda-repair", id); again == nil || again.Status != 412 || f.writes != 1 {
			t.Fatal("stale or already repaired function was rewritten")
		}
	}
}

func TestPracticeLambdaRejectsWrongScopeAndUnpinnedCode(t *testing.T) {
	f := newLambdaFixture(t)
	for _, input := range [][2]string{{"lambda-delete", ""}, {"lambda-repair", ""}, {"lambda-repair", "bad"}, {"lambda-source", originalID}} {
		if f.s.practiceLambda(t.Context(), input[0], input[1]) != nil || f.reads != 0 || f.writes != 0 {
			t.Fatal("invalid command reached the service", input[0])
		}
	}
	f.expired = true
	if f.s.practiceLambda(t.Context(), "lambda-repair", originalID) != nil || f.reads != 0 || f.writes != 0 {
		t.Fatal("expired practice session issued a request")
	}
	f.expired = false
	f.source += "# different fixture\n"
	if f.s.practiceLambda(t.Context(), "lambda-source", "") != nil ||
		f.s.practiceLambda(t.Context(), "lambda-repair", originalID) != nil || f.writes != 0 {
		t.Fatal("unapproved source escaped or was overwritten")
	}
}

func TestPracticeLambdaRefusesUnverifiedSave(t *testing.T) {
	f := newLambdaFixture(t)
	f.conflict = true
	result := f.s.practiceLambda(t.Context(), "lambda-repair", originalID)
	raw, _ := json.Marshal(result)
	if result == nil || result.Status != 412 || strings.Contains(string(raw), "not-for-the-bridge") || f.writes != 1 {
		t.Fatal("revision conflict was hidden or retried")
	}
	f.conflict, f.loseWrite = false, true
	if result := f.s.practiceLambda(t.Context(), "lambda-repair", originalID); result != nil || f.writes != 2 {
		t.Fatal("PUT acknowledgement alone was accepted as persistence")
	}
}
