package consolesession

import (
	"context"
	"io"
	"net/http"
	"strings"
	"testing"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

func TestPracticeStorageUsesParticipantAndReadsSavedSettings(t *testing.T) {
	ctx := context.Background()
	saved := false
	calls := 0
	s, err := newSession(roundTrip(func(req *http.Request) (*http.Response, error) {
		if req.URL.Host != "127.0.0.1:4566" || req.Header.Get("X-Simulator-Token") != "" {
			t.Fatal("storage must use the local participant session")
		}
		resp := &http.Response{StatusCode: 200, Header: make(http.Header), Request: req}
		reply := ""
		switch req.URL.RequestURI() {
		case login:
			resp.StatusCode = 303
			resp.Header.Set("Location", "/_simulator/console/")
			resp.Header.Set("Set-Cookie", "native_session=fixture; Path=/; HttpOnly")
		case accounts:
			if _, err := req.Cookie("native_session"); err != nil {
				t.Fatal("unauthenticated capabilities request")
			}
			reply = `{"principal":"fridge-participant","identitySelection":false}`
		case storageBlockPath:
			calls++
			if _, err := req.Cookie("native_session"); err != nil || req.Header.Get("X-Simulator-Region") != "us-east-1" {
				t.Fatal("storage requires the participant cookie and exercise region")
			}
			if req.Method == "PUT" {
				body, err := io.ReadAll(req.Body)
				if err != nil || string(body) != blockingSettings {
					t.Fatal("unexpected S3 settings")
				}
				resp.StatusCode, saved = 204, true
			} else if saved {
				reply = blockingSettings
			} else {
				reply = strings.Replace(blockingSettings, "true", "false", 1)
			}
		default:
			t.Fatal("unexpected request", req.URL.RequestURI())
		}
		resp.Body = io.NopCloser(strings.NewReader(reply))
		return resp, nil
	}))
	if err != nil {
		t.Fatal(err)
	}
	if got := s.practiceStorage(ctx, "storage-block-enable"); got != nil {
		t.Fatal("write before login")
	}
	if err := s.SignIn(ctx, practicePrincipal, strings.Repeat("x", 32)); err != nil {
		t.Fatal(err)
	}
	if got := s.practiceStorage(ctx, "storage-block-read"); got == nil || !strings.Contains(got.Body, "false") {
		t.Fatalf("initial storage settings not read: %v", got)
	}
	if got := s.practiceStorage(ctx, "storage-delete"); got != nil {
		t.Fatal("accepted unrecognized operation")
	}
	if got := s.practiceStorage(ctx, "storage-block-enable"); got == nil || got.Status != 204 {
		t.Fatalf("mutation not acknowledged: %v", got)
	}
	if got := s.practiceStorage(ctx, "storage-block-read"); got == nil || strings.Contains(got.Body, "false") || calls != 3 {
		t.Fatalf("saved settings not read from the same service: %v", got)
	}
}

func TestStorageProjectionDropsNonExerciseBucketAndNames(t *testing.T) {
	buckets := "<ListAllMyBucketsResult><Buckets><Bucket><Name>" + practiceBucket + "</Name><BucketRegion>us-east-1</BucketRegion></Bucket><Bucket><Name>other-bucket</Name><BucketRegion>us-east-1</BucketRegion></Bucket></Buckets></ListAllMyBucketsResult>"
	out, ok := projectStorageXML("storage-list", []byte(buckets))
	if !ok || !strings.Contains(out, practiceBucket) || strings.Contains(out, "other-bucket") {
		t.Fatalf("incorrect bucket projection: %q", out)
	}
	objects := "<ListBucketResult><Name>" + practiceBucket + "</Name><Contents><Key>incident-report.txt</Key></Contents><Contents><Key>other-key</Key></Contents></ListBucketResult>"
	out, ok = projectStorageXML("storage-objects", []byte(objects))
	if !ok || !strings.Contains(out, "incident-report.txt") || strings.Contains(out, "other-key") {
		t.Fatalf("incorrect object projection: %q", out)
	}
}

func TestIncidentNoteDoesNotReturnArbitraryStoredContent(t *testing.T) {
	id := []byte("SIMK1111111111111111")
	note := []byte(incidentevidence.Report(string(id)))
	if !isSanitizedIncidentNote(id, note) || isSanitizedIncidentNote(id, []byte("unexpected object")) ||
		isSanitizedIncidentNote(id, []byte(incidentevidence.Report("SIMK2222222222222222"))) ||
		isSanitizedIncidentNote(append(id, ' '), note) {
		t.Fatal("incorrect sanitized incident-note contract")
	}
}
