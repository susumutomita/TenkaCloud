package consolesession

import (
	"context"
	"io"
	"net/http"
	"net/url"
	"strings"
	"testing"
)

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(req *http.Request) (*http.Response, error) { return f(req) }

func TestNativeLoginUsesPrivateJarAndRejectsOperator(t *testing.T) {
	ctx := context.Background()
	valid := strings.Repeat("p", 32)
	admin := strings.Repeat("a", 32)
	logouts := 0
	wire := roundTrip(func(req *http.Request) (*http.Response, error) {
		if req.URL.Scheme != "http" || req.URL.Host != "127.0.0.1:4566" ||
			req.Header.Get("X-Simulator-Token") != "" || req.Header.Get("X-Simulator-Principal") != "" {
			t.Fatal("request escaped native console authentication")
		}
		resp := &http.Response{StatusCode: 401, Header: make(http.Header), Body: io.NopCloser(strings.NewReader("")), Request: req}
		cookie, _ := req.Cookie("native_session")
		switch req.URL.Path {
		case login:
			if req.Method != http.MethodPost || req.ParseForm() != nil {
				t.Fatal("expected native login form")
			}
			var session string
			switch req.Form.Get("token") {
			case valid:
				session = "participant-fixture"
			case admin:
				session = "operator-fixture"
			default:
				return resp, nil
			}
			resp.StatusCode = 303
			resp.Header.Set("Location", "/_simulator/console/")
			resp.Header.Set("Set-Cookie", (&http.Cookie{
				Name: "native_session", Value: session, Path: "/", HttpOnly: true, SameSite: http.SameSiteStrictMode,
			}).String())
		case accounts:
			if cookie == nil {
				return resp, nil
			}
			resp.StatusCode = 200
			payload := `{"principal":"contestant","identitySelection":false}`
			if cookie.Value == "operator-fixture" {
				payload = `{"principal":"contestant","identitySelection":true}`
			}
			resp.Body = io.NopCloser(strings.NewReader(payload))
		case logout:
			if req.Method != http.MethodPost || cookie == nil {
				t.Fatal("logout must revoke the native session")
			}
			logouts++
			resp.StatusCode = 204
		default:
			t.Fatalf("unexpected endpoint %s", req.URL.Path)
		}
		return resp, nil
	})
	first, err := newSession(wire)
	if err != nil {
		t.Fatal(err)
	}
	second, err := newSession(wire)
	if err != nil {
		t.Fatal(err)
	}
	if err := first.SignIn(ctx, "contestant", valid); err != nil || !first.Active(ctx) || second.Active(ctx) {
		t.Fatalf("expected a session specific to first guest: %v", err)
	}
	if err := second.SignIn(ctx, "contestant", admin); err == nil || second.Active(ctx) || !first.Active(ctx) {
		t.Fatal("operator session or state sharing was accepted")
	}
	uri, _ := url.Parse(origin)
	if got := second.client.Jar.Cookies(uri); len(got) != 0 {
		t.Fatal("rejected operator session was not erased")
	}
	if err := first.SignOut(ctx); err != nil || first.Active(ctx) || logouts != 2 {
		t.Fatalf("native participant session was not revoked: %v", err)
	}
}
