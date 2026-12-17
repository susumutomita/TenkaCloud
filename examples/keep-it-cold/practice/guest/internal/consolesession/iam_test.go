package consolesession

import (
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

const (
	incidentID   = "SIMK0123456789ABCDEF"
	secondID     = "SIMKFEDCBA9876543210"
	iamNamespace = "https://iam.amazonaws.com/doc/2010-05-08/"
)

func iamPage(action, list, members string) string {
	return `<` + action + `Response xmlns="` + iamNamespace + `"><` + action + `Result><` + list + `>` + members + `</` + list + `><IsTruncated>false</IsTruncated></` + action + `Result><ResponseMetadata><RequestId>filtered</RequestId></ResponseMetadata></` + action + `Response>`
}

func keyPage(status, second string) string {
	row := func(id, state string) string {
		return `<member><UserName>` + incidentevidence.Owner + `</UserName><AccessKeyId>` + id + `</AccessKeyId><Status>` + state + `</Status><CreateDate>2026-12-10T15:20:35Z</CreateDate><Unrelated>filtered</Unrelated></member>`
	}
	return iamPage("ListAccessKeys", "AccessKeyMetadata", row(secondID, second)+row(incidentID, status))
}

func iamFixture(t *testing.T, handler func(url.Values) (int, string)) *Session {
	t.Helper()
	s, err := newSession(roundTrip(func(req *http.Request) (*http.Response, error) {
		if req.URL.Host != "127.0.0.1:4566" || req.URL.Scheme != "http" || req.Header.Get("X-Simulator-Token") != "" || req.Header.Get("X-Simulator-Principal") != "" || req.Header.Get("Authorization") != "" {
			t.Fatal("unexpected authority")
		}
		if _, err := req.Cookie("native_session"); err != nil {
			t.Fatal("missing private participant session")
		}
		resp := &http.Response{StatusCode: http.StatusOK, Header: make(http.Header), Request: req}
		var payload string
		switch req.URL.RequestURI() {
		case accounts:
			payload = `{"principal":"fridge-participant","identitySelection":false}`
		case "/":
			if req.Method != http.MethodPost || req.Header.Get("X-Simulator-Service") != "iam" ||
				req.Header.Get("Content-Type") != "application/x-www-form-urlencoded" || req.ParseForm() != nil ||
				req.Form.Get("Version") != "2010-05-08" {
				t.Fatal("not an IAM Query request")
			}
			resp.Header.Set("X-Simulator-IAM-Decision", "allowed")
			resp.StatusCode, payload = handler(req.Form)
		default:
			t.Fatal("unexpected endpoint")
		}
		resp.Body = io.NopCloser(strings.NewReader(payload))
		return resp, nil
	}))
	if err != nil {
		t.Fatal(err)
	}
	endpoint, _ := url.Parse(origin)
	s.client.Jar.SetCookies(endpoint, []*http.Cookie{{Name: "native_session", Value: "fixture", Path: "/"}})
	s.identity = practicePrincipal
	return s
}

func TestPracticeIAMProjectsOnlyNativeExerciseMetadata(t *testing.T) {
	s := iamFixture(t, func(form url.Values) (int, string) {
		if form.Get("MaxItems") != "100" {
			t.Fatal("bad page size")
		}
		switch form.Get("Action") {
		case "ListRoles":
			if len(form) != 3 {
				t.Fatal("unscoped role list")
			}
			return 200, iamPage("ListRoles", "Roles", `<member><RoleName>filtered</RoleName></member><member><RoleName>executor</RoleName><RoleId>AROA0123456789ABCDEF</RoleId><Arn>`+practiceRoleARN+`</Arn><Path>/</Path><CreateDate>2026-12-13T01:02:03.123Z</CreateDate><AssumeRolePolicyDocument>`+url.QueryEscape(practiceRoleTrust)+`</AssumeRolePolicyDocument><MaxSessionDuration>3600</MaxSessionDuration></member>`)
		case "ListUsers":
			if len(form) != 3 {
				t.Fatal("unscoped user list")
			}
			return 200, iamPage("ListUsers", "Users", `<member><UserName>filtered</UserName></member><member><UserName>`+incidentevidence.Owner+`</UserName><Arn>`+practiceIAMUserARN+`</Arn></member>`)
		case "ListAccessKeys":
			if len(form) != 4 || form.Get("UserName") != incidentevidence.Owner {
				t.Fatal("unscoped key list")
			}
			return 200, keyPage("Active", "Active")
		default:
			t.Fatal("unexpected IAM action")
		}
		return 500, ""
	})
	for action, want := range map[string][]string{
		"iam-roles": {"<ListRolesResponse", practiceRoleARN, "<Roles><member>", "<AssumeRolePolicyDocument>"},
		"iam-users": {"<ListUsersResponse", practiceIAMUserARN, "<Users><member>"},
		"iam-keys":  {"<ListAccessKeysResponse", incidentID, secondID, "<AccessKeyMetadata><member>", "<Status>Active</Status>"},
	} {
		got := s.practiceIAM(t.Context(), action)
		if got == nil || got.Status != 200 || strings.Contains(got.XML, "filtered") {
			t.Fatalf("unexpected %s projection: %v", action, got)
		}
		for _, field := range append(want, `xmlns="`+iamNamespace+`"`, "<IsTruncated>false</IsTruncated>") {
			if !strings.Contains(got.XML, field) {
				t.Fatalf("%s missing %s: %s", action, field, got.XML)
			}
		}
	}
}

func TestPracticeIAMOnlyDeactivatesSeededKeyAndVerifiesReadback(t *testing.T) {
	record := filepath.Join(t.TempDir(), "inert-id")
	if err := os.WriteFile(record, []byte(incidentID), 0600); err != nil {
		t.Fatal(err)
	}
	status := "Active"
	writes, reads := 0, 0
	persist := false
	s := iamFixture(t, func(form url.Values) (int, string) {
		if form.Get("UserName") != incidentevidence.Owner {
			t.Fatal("incorrect owner")
		}
		switch form.Get("Action") {
		case "ListAccessKeys":
			reads++
			return 200, keyPage(status, "Inactive")
		case "UpdateAccessKey":
			writes++
			if len(form) != 5 || form.Get("AccessKeyId") != incidentID || form.Get("Status") != "Inactive" {
				t.Fatal("unexpected key mutation")
			}
			if persist {
				status = "Inactive"
			}
			return 200, `<UpdateAccessKeyResponse xmlns="` + iamNamespace + `"><ResponseMetadata><RequestId>filtered</RequestId></ResponseMetadata></UpdateAccessKeyResponse>`
		default:
			t.Fatal("unexpected IAM action")
		}
		return 500, ""
	})
	invoke := func(action string) *iamResult { return s.iamForRecord(t.Context(), action, record) }
	disable := "iam-deactivate:" + incidentID
	for _, action := range []string{"iam-activate:" + incidentID, disable + " ", "iam-deactivate:other", "iam-unknown"} {
		if invoke(action) != nil {
			t.Fatal("accepted unrecognized command")
		}
	}
	if got := invoke("iam-deactivate:" + secondID); got == nil || got.Status != 403 {
		t.Fatal("did not refuse sibling key")
	}
	s.identity = "other"
	if invoke(disable) != nil || writes != 0 || reads != 0 {
		t.Fatal("operation before validating identity and target")
	}
	s.identity = practicePrincipal
	if invoke(disable) != nil || writes != 1 || reads != 1 {
		t.Fatal("write acknowledgement or inactive sibling treated as recovery")
	}
	persist = true
	got := invoke(disable)
	if got == nil || got.Status != 200 || got.XML != `<UpdateAccessKeyResponse xmlns="`+iamNamespace+`"></UpdateAccessKeyResponse>` || writes != 2 || reads != 2 {
		t.Fatalf("missing confirmation of exact key change: %v", got)
	}
}

func TestPracticeIAMRejectsUntrustedIncidentFile(t *testing.T) {
	dir := t.TempDir()
	record := filepath.Join(dir, "private")
	link := filepath.Join(dir, "link")
	if err := os.WriteFile(record, []byte(incidentID), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(record, link); err != nil {
		t.Fatal(err)
	}
	if !matchesIncidentRecord(record, incidentID) || matchesIncidentRecord(link, incidentID) || matchesIncidentRecord(dir, incidentID) || matchesIncidentRecord(record, secondID) {
		t.Fatal("incorrect file matching")
	}
	if err := os.Chmod(record, 0644); err != nil {
		t.Fatal(err)
	}
	if matchesIncidentRecord(record, incidentID) {
		t.Fatal("accepted public record")
	}
}

func TestPracticeIAMRejectsIncompleteOrUnrelatedKeyData(t *testing.T) {
	valid := keyPage("Active", "Inactive")
	for _, response := range []string{
		strings.Replace(valid, iamNamespace, "other", 1),
		strings.Replace(valid, "false", "true", 1),
		strings.Replace(valid, secondID, incidentID, 1),
		strings.Replace(valid, incidentevidence.Owner, "other", 1),
		strings.Replace(valid, secondID, "unknown", 1),
		strings.Replace(valid, "Inactive", "Activating", 1),
		strings.Replace(valid, "2026-12-10", "invalid", 1),
		valid + "<unexpected/>",
		valid + strings.Repeat(" ", 64<<10),
		"<Error/>",
	} {
		s := iamFixture(t, func(url.Values) (int, string) { return 200, response })
		if got := s.practiceIAM(t.Context(), "iam-keys"); got != nil {
			t.Fatal("invalid native metadata accepted")
		}
	}
	denied := iamFixture(t, func(url.Values) (int, string) { return 403, "private error" })
	if got := denied.practiceIAM(t.Context(), "iam-keys"); got == nil || got.Status != 403 || strings.Contains(got.XML, "private") {
		t.Fatal("native denial was lost or leaked")
	}
}
