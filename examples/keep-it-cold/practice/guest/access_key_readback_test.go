package main

import (
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestAccessKeyReadbackRequiresExactInactiveKey(t *testing.T) {
	const user, target, other = "exercise-owner", "INERT-KEY-ONE", "INERT-KEY-TWO"
	key := func(user, id, status string) string {
		return "<member><UserName>" + user + "</UserName><AccessKeyId>" + id +
			"</AccessKeyId><Status>" + status + "</Status></member>"
	}
	page := func(keys, pagination string) string {
		return "<ListAccessKeysResponse><ListAccessKeysResult><AccessKeyMetadata>" + keys +
			"</AccessKeyMetadata>" + pagination + "</ListAccessKeysResult></ListAccessKeysResponse>"
	}
	last := "<IsTruncated>false</IsTruncated>"
	next := "<IsTruncated>true</IsTruncated><Marker>second</Marker>"
	for _, tc := range []struct {
		name          string
		pages         []string
		want, wantErr bool
	}{
		{"exact-match", []string{page(key(user, target, "Inactive"), last)}, true, false},
		{"wrong-key-inactive", []string{page(key(user, other, "Inactive"), last)}, false, false},
		{"matching-key-still-active", []string{page(key(user, target, "Active")+key(user, other, "Inactive"), last)}, false, false},
		{"empty-list", []string{page("", last)}, false, false},
		{"later-page", []string{page(key(user, other, "Active"), next), page(key(user, target, "Inactive"), last)}, true, false},
		{"wrong-user", []string{page(key("another-owner", target, "Inactive"), last)}, false, true},
		{"duplicate-target", []string{page(key(user, target, "Inactive")+key(user, target, "Active"), last)}, false, true},
		{"missing-pagination", []string{page(key(user, target, "Inactive"), "")}, false, true},
		{"unavailable", []string{"<Error>unsupported</Error>"}, false, true},
		{"pagination-cycle", []string{page(key(user, target, "Inactive"), next), page("", next)}, false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			i := 0
			client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
				if r.URL.Host != "127.0.0.1:4566" || r.Header.Get("X-Simulator-Service") != "iam" ||
					r.Header.Get("X-Simulator-Token") != "fixture" || r.Method != http.MethodPost || r.URL.Path != "/" {
					t.Fatal("not a native loopback IAM query")
				}
				if err := r.ParseForm(); err != nil || r.Form.Get("Action") != "ListAccessKeys" ||
					r.Form.Get("UserName") != user || r.Form.Get("Version") != "2010-05-08" ||
					(i == 0 && r.Form.Get("Marker") != "") || (i > 0 && r.Form.Get("Marker") != "second") {
					t.Fatal("unexpected IAM query")
				}
				if i >= len(tc.pages) {
					t.Fatal("unexpected extra page")
				}
				reply := tc.pages[i]
				i++
				code := http.StatusOK
				if tc.name == "unavailable" {
					code = http.StatusNotImplemented
				}
				return &http.Response{StatusCode: code, Body: io.NopCloser(strings.NewReader(reply))}, nil
			})}
			got, err := accessKeyInactive(client, "fixture", user, target)
			if got != tc.want || (err != nil) != tc.wantErr || i != len(tc.pages) {
				t.Fatalf("inactive=%t err=%v pages=%d", got, err, i)
			}
		})
	}
}
