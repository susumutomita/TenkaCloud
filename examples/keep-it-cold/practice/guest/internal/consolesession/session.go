// Package consolesession keeps the native console session inside the exercise
// guest. The browser does not see cookies from the virtual HTTP connection.
package consolesession

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/cookiejar"
	"net/url"
	"regexp"
	"strings"
	"time"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
)

const (
	practicePrincipal = "fridge-participant"
)

const (
	origin   = "http://127.0.0.1:4566"
	accounts = "/_simulator/v1/capabilities"
	login    = "/_simulator/login"
	logout   = "/_simulator/logout"
	issue    = "/_simulator/v1/access"
)

var principalName = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)
var localToken = regexp.MustCompile(`^[A-Za-z0-9_-]{32,256}$`)
var errSignIn = errors.New("participant console sign-in refused")

// A session belongs to one guest/process. Do not share it across players or
// call it concurrently; a single owner handles its browser messages in order.
type Session struct {
	client   *http.Client
	identity string
}

func New() (*Session, error) {
	dialer := &net.Dialer{Timeout: time.Second}
	wire := &http.Transport{
		DialContext:       dialer.DialContext,
		DisableKeepAlives: true,
	}
	return newSession(wire)
}

func newSession(wire http.RoundTripper) (*Session, error) {
	jar, err := cookiejar.New(nil)
	if err != nil {
		return nil, errSignIn
	}
	return &Session{client: &http.Client{
		Timeout:       5 * time.Second,
		Transport:     wire,
		Jar:           jar,
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}}, nil
}

func (s *Session) call(ctx context.Context, method, path string, fields url.Values) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, method, origin+path, strings.NewReader(fields.Encode()))
	if err != nil {
		return nil, errSignIn
	}
	if fields != nil {
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	}
	resp, err := s.client.Do(req)
	if err != nil {
		return nil, errSignIn
	}
	return resp, nil
}

func (s *Session) capabilities(ctx context.Context, expected string) bool {
	resp, err := s.call(ctx, http.MethodGet, accounts, nil)
	if err != nil {
		return false
	}
	defer resp.Body.Close()
	var payload struct {
		Principal         string `json:"principal"`
		IdentitySelection *bool  `json:"identitySelection"`
	}
	const maxCapabilities = 2 << 20
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxCapabilities+1))
	return err == nil && len(body) <= maxCapabilities && resp.StatusCode == http.StatusOK &&
		json.Unmarshal(body, &payload) == nil && payload.Principal == expected &&
		payload.IdentitySelection != nil && !*payload.IdentitySelection
}

// SignIn calls the Simulator's real login. Only a native participant identity
// matching this exercise is accepted; a valid operator login is also refused.
func (s *Session) SignIn(ctx context.Context, expected, token string) error {
	if !principalName.MatchString(expected) || expected == "simulator-admin" ||
		!localToken.MatchString(token) {
		return errSignIn
	}
	if err := s.SignOut(ctx); err != nil {
		return errSignIn
	}
	resp, err := s.call(ctx, http.MethodPost, login, url.Values{"token": {token}})
	if err != nil {
		_ = s.SignOut(ctx)
		return errSignIn
	}
	location, _ := resp.Location()
	resp.Body.Close()
	if resp.StatusCode != http.StatusSeeOther || location == nil ||
		location.String() != origin+"/_simulator/console/" || !s.capabilities(ctx, expected) {
		_ = s.SignOut(ctx)
		return errSignIn
	}
	s.identity = expected
	return nil
}

// Active rereads the native capability gate. Expiry or loss of the guest
// session is not turned into a positive cached result.
func (s *Session) Active(ctx context.Context) bool {
	return s.identity != "" && s.capabilities(ctx, s.identity)
}

// SignOut discards the local jar even if the process is being stopped and the
// upstream request can no longer complete.
func (s *Session) SignOut(ctx context.Context) error {
	s.identity = ""
	old := s.client.Jar
	jar, err := cookiejar.New(nil)
	if err != nil {
		return errSignIn
	}
	originURL, _ := url.Parse(origin)
	// No credentials exist on a newly constructed session.
	if len(old.Cookies(originURL)) == 0 {
		s.client.Jar = jar
		return nil
	}
	defer func() { s.client.Jar = jar }()
	resp, err := s.call(ctx, http.MethodPost, logout, nil)
	if err != nil {
		return errSignIn
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusNoContent && resp.StatusCode != http.StatusUnauthorized {
		return errSignIn
	}
	return nil
}

type consoleReply struct {
	OK      bool            `json:"ok"`
	Logs    json.RawMessage `json:"logs,omitempty"`
	Storage *storageResult  `json:"storage,omitempty"`
	IAM     *iamResult      `json:"iam,omitempty"`
	Lambda  *lambdaResult   `json:"lambda,omitempty"`
	Trail   *trailResult    `json:"trail,omitempty"`
}

type consoleMessage struct {
	Action   string `json:"action"`
	Token    string `json:"token,omitempty"`
	Revision string `json:"revision,omitempty"`
	// Set for trail-events only.
	Lookup *trailLookup `json:"lookup,omitempty"`
}

// Serve accepts the auth lifecycle on private process stdio. Its response
// never includes native cookies, headers, credentials, or echoed input.
func Serve(input io.Reader, output io.Writer, expected string) error {
	return serve(input, output, expected, nil)
}

// ServePractice provides the fixed participant lifecycle and scoped reads.
// Operator credentials are read by the trusted guest process only.
func ServePractice(input io.Reader, output io.Writer, credential func() (string, error)) error {
	if credential == nil {
		return errSignIn
	}
	return serve(input, output, practicePrincipal, credential)
}

func serve(input io.Reader, output io.Writer, expected string, credential func() (string, error)) error {
	if !principalName.MatchString(expected) || expected == "simulator-admin" {
		return errSignIn
	}
	s, err := New()
	if err != nil {
		return errSignIn
	}
	defer func() {
		ctx, cancel := context.WithTimeout(context.Background(), time.Second)
		defer cancel()
		_ = s.SignOut(ctx)
	}()
	scanner := bufio.NewScanner(input)
	scanner.Buffer(make([]byte, 1024), 4096)
	encoder := json.NewEncoder(output)
	for scanner.Scan() {
		var msg consoleMessage
		d := json.NewDecoder(bytes.NewReader(scanner.Bytes()))
		d.DisallowUnknownFields()
		result := consoleReply{}
		if err := d.Decode(&msg); err == nil && d.Decode(new(any)) == io.EOF && (msg.Revision == "" || msg.Action == "lambda-repair") &&
			(msg.Lookup != nil) == (msg.Action == "trail-events") {
			ctx := context.Background()
			switch {
			case msg.Action == "open" && msg.Token == "" && credential != nil:
				result.OK = s.openPractice(ctx, credential) == nil
			case msg.Action == "sign-in" && credential == nil:
				result.OK = s.SignIn(ctx, expected, msg.Token) == nil
			case msg.Token == "" && msg.Action == "status":
				result.OK = s.Active(ctx)
			case msg.Token == "" && msg.Action == "sign-out":
				result.OK = s.SignOut(ctx) == nil
			case msg.Token == "" && credential != nil && strings.HasPrefix(msg.Action, "storage-"):
				result.Storage = s.practiceStorage(ctx, msg.Action)
				result.OK = result.Storage != nil
			case msg.Token == "" && credential != nil && strings.HasPrefix(msg.Action, "iam-"):
				result.IAM = s.practiceIAM(ctx, msg.Action)
				result.OK = result.IAM != nil
			case msg.Token == "" && credential != nil && strings.HasPrefix(msg.Action, "lambda-"):
				result.Lambda = s.practiceLambda(ctx, msg.Action, msg.Revision)
				result.OK = result.Lambda != nil
			case msg.Token == "" && credential != nil && msg.Action == "trail-events":
				result.Trail = s.practiceTrail(ctx, *msg.Lookup)
				result.OK = result.Trail != nil
			case msg.Token == "" && credential != nil && isLogRead(msg.Action):
				result.Logs = s.readPracticeLogs(ctx, msg.Action)
				result.OK = len(result.Logs) != 0
			}
		}
		if err := encoder.Encode(result); err != nil {
			return err
		}
	}
	return scanner.Err()
}

func isLogRead(kind string) bool {
	switch kind {
	case "log-groups", "log-streams", "log-app", "log-changes":
		return true
	}
	return false
}

func (s *Session) readPracticeLogs(ctx context.Context, kind string) json.RawMessage {
	if s.identity != practicePrincipal || !isLogRead(kind) || !s.Active(ctx) {
		return nil
	}
	// Read via the native participant session and the same exercise log
	// allowlist as the existing reader. No host token is sent with this call.
	data, err := (exerciselogs.Log{Client: s.client, Region: exerciselogs.ARM64Region}).Read(kind)
	if err != nil || len(data) > 120<<10 || !json.Valid(data) {
		return nil
	}
	return data
}
