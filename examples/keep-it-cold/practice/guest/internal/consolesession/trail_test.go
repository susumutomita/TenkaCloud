package consolesession

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestPracticeTrailReadsTheHistoryAsTheParticipant(t *testing.T) {
	status, body, sent := 200, `{"Events":[]}`, []string{}
	signedIn := true
	s, err := newSession(roundTrip(func(req *http.Request) (*http.Response, error) {
		resp := &http.Response{StatusCode: 200, Header: make(http.Header), Request: req}
		reply := `{"principal":"fridge-participant","identitySelection":false}`
		if req.URL.Path == accounts && !signedIn {
			resp.StatusCode = 401
		}
		if req.URL.Path == "/" {
			if req.Header.Get("X-Simulator-Token") != "" || req.Header.Get("X-Simulator-Service") != "cloudtrail" ||
				!strings.HasSuffix(req.Header.Get("X-Amz-Target"), ".LookupEvents") || req.Header.Get("X-Simulator-Region") != "us-east-1" {
				t.Fatalf("unexpected request: %v", req.Header)
			}
			data, _ := io.ReadAll(req.Body)
			sent = append(sent, string(data))
			resp.StatusCode, reply = status, body
		}
		resp.Body = io.NopCloser(strings.NewReader(reply))
		return resp, nil
	}))
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	if s.practiceTrail(ctx, trailLookup{}) != nil {
		t.Fatal("read before login")
	}
	s.identity = practicePrincipal
	if got := s.practiceTrail(ctx, trailLookup{Key: "AccessKeyId", Value: "SIMK0123456789ABCDEF", Token: "0a"}); got == nil || got.Status != 200 || string(got.Data) != body {
		t.Fatalf("unexpected page: %+v", got)
	}
	if len(sent) != 1 || sent[0] != `{"LookupAttributes":[{"AttributeKey":"AccessKeyId","AttributeValue":"SIMK0123456789ABCDEF"}],"NextToken":"0a"}` {
		t.Fatalf("unexpected lookup: %v", sent)
	}
	for _, q := range []trailLookup{{Key: "ResourceName", Value: "x"}, {Key: "EventName"}, {Value: "x"}, {Token: "a b"}, {Key: "EventName", Value: strings.Repeat("x", 257)}} {
		if s.practiceTrail(ctx, q) != nil {
			t.Fatalf("accepted %+v", q)
		}
	}
	if len(sent) != 1 {
		t.Fatal("a refused lookup reached the Simulator")
	}
	for _, status = range []int{400, 403} {
		if got := s.practiceTrail(ctx, trailLookup{}); got == nil || got.Status != status || string(got.Data) != "{}" {
			t.Fatalf("%d: %+v", status, got)
		}
	}
	for _, reply := range []struct {
		status int
		body   string
	}{{500, "{}"}, {200, "{}"}, {200, "not JSON"}, {200, `{"Events":[` + strings.Repeat(" ", 200<<10) + `]}`}} {
		status, body = reply.status, reply.body
		if s.practiceTrail(ctx, trailLookup{}) != nil {
			t.Fatalf("%d %.20s must not look like a history", status, body)
		}
	}
	signedIn = false
	if s.practiceTrail(ctx, trailLookup{}) != nil {
		t.Fatal("read after the session ended")
	}
}

// The lookup belongs to one action of the private pipe.
func TestServeRefusesALookupOnAnotherAction(t *testing.T) {
	var out bytes.Buffer
	in := strings.NewReader(`{"action":"trail-events"}` + "\n" + `{"action":"sign-out","lookup":{}}` + "\n")
	if err := ServePractice(in, &out, func() (string, error) { return "", errSignIn }); err != nil {
		t.Fatal(err)
	}
	if out.String() != "{\"ok\":false}\n{\"ok\":false}\n" {
		t.Fatalf("unexpected replies: %s", out.String())
	}
}
