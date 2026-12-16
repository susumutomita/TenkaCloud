package consolesession

import (
	"context"
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestOpenPracticeNeverUsesOperatorForTheParticipantSession(t *testing.T) {
	ctx := context.Background()
	operator, participant := strings.Repeat("a", 32), strings.Repeat("b", 32)
	issued := 0
	wire := roundTrip(func(req *http.Request) (*http.Response, error) {
		resp := &http.Response{StatusCode: 401, Header: make(http.Header), Body: io.NopCloser(strings.NewReader("")), Request: req}
		if req.URL.Scheme != "http" || req.URL.Host != "127.0.0.1:4566" {
			t.Fatal("unexpected authority")
		}
		if req.URL.Path == issue {
			data, err := io.ReadAll(req.Body)
			if err != nil || req.Method != "POST" || string(data) != `{"Principal":"fridge-participant"}` ||
				req.Header.Get("Cookie") != "" || req.Header.Get("X-Simulator-Token") != operator {
				t.Fatal("incorrectly scoped participant issuance")
			}
			issued++
			resp.StatusCode = 200
			resp.Body = io.NopCloser(strings.NewReader(`{"AccessToken":"` + participant + `","Principal":"fridge-participant"}`))
			return resp, nil
		}
		if req.Header.Get("X-Simulator-Token") != "" || req.Header.Get("X-Simulator-Principal") != "" {
			t.Fatal("credential or identity override reached the participant API")
		}
		switch req.URL.Path {
		case login:
			if req.Method != "POST" || req.ParseForm() != nil || req.Form.Get("token") != participant {
				t.Fatal("login must use the distinct participant token")
			}
			resp.StatusCode = 303
			resp.Header.Set("Location", "/_simulator/console/")
			resp.Header.Set("Set-Cookie", "native=local-test; Path=/; HttpOnly; SameSite=Strict")
		case accounts:
			if cookie, _ := req.Cookie("native"); cookie != nil {
				resp.StatusCode = 200
				resp.Body = io.NopCloser(strings.NewReader(`{"principal":"fridge-participant","identitySelection":false}`))
			}
		case logout:
			resp.StatusCode = 204
		default:
			t.Fatal("unexpected path")
		}
		return resp, nil
	})
	s, err := newSession(wire)
	if err != nil {
		t.Fatal(err)
	}
	read := func() (string, error) { return operator, nil }
	if err := s.openPractice(ctx, read); err != nil || !s.Active(ctx) {
		t.Fatalf("native participant bootstrap failed: %v", err)
	}
	if err := s.openPractice(ctx, read); err != nil || issued != 1 {
		t.Fatalf("open must reuse the live session: %v", err)
	}
	if err := s.SignOut(ctx); err != nil || s.Active(ctx) {
		t.Fatalf("explicit sign-out did not remove the session: %v", err)
	}
}

func TestOpenPracticeRejectsMismatchOrRedirect(t *testing.T) {
	for _, fixture := range []struct {
		name, body string
		status     int
	}{
		{"wrong principal", `{"AccessToken":"` + strings.Repeat("b", 32) + `","Principal":"simulator-admin"}`, 200},
		{"operator token", `{"AccessToken":"` + strings.Repeat("a", 32) + `","Principal":"fridge-participant"}`, 200},
		{"redirect", "not a token", 303},
		{"oversized response", strings.Repeat("x", 4097), 200},
	} {
		t.Run(fixture.name, func(t *testing.T) {
			wire := roundTrip(func(req *http.Request) (*http.Response, error) {
				if req.URL.Path != issue {
					t.Fatal("rejected issuance must not log in or follow a redirect")
				}
				return &http.Response{
					StatusCode: fixture.status,
					Header:     http.Header{"Location": {"/_simulator/login"}},
					Body:       io.NopCloser(strings.NewReader(fixture.body)),
					Request:    req,
				}, nil
			})
			s, err := newSession(wire)
			if err != nil {
				t.Fatal(err)
			}
			if s.openPractice(context.Background(), func() (string, error) {
				return strings.Repeat("a", 32), nil
			}) == nil || s.identity != "" {
				t.Fatal("bad issuance became a signed-in session")
			}
		})
	}
}
