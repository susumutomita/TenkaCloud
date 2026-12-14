package main

import (
	"encoding/xml"
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestStorageSavesOnlyExerciseBucketAndKeepsPartialValues(t *testing.T) {
	o, err := decodeOperation(strings.NewReader(`{"kind":"s3-write","block":{"BlockPublicAcls":true,"IgnorePublicAcls":true,"BlockPublicPolicy":true,"RestrictPublicBuckets":false}}`))
	if err != nil {
		t.Fatal(err)
	}
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		if r.URL.Host != "127.0.0.1:4566" || r.Header.Get("X-Simulator-Token") != "fixture" {
			t.Fatalf("unexpected destination: %s", r.URL)
		}
		defer r.Body.Close()
		if r.Header.Get("X-Simulator-Service") == "logs" {
			// The browser's saved state must not depend on the log delivery.
			return &http.Response{StatusCode: 503, Body: io.NopCloser(strings.NewReader(""))}, nil
		}
		if r.Method != http.MethodPut || r.URL.Path != "/"+exerciseBucket ||
			r.URL.RawQuery != "publicAccessBlock" || r.Header.Get("X-Simulator-Service") != "s3" {
			t.Fatalf("unexpected S3 request: %s %s", r.Method, r.URL)
		}
		var b publicAccessBlock
		if err := xml.NewDecoder(r.Body).Decode(&b); err != nil || !b.complete() || b.allBlocked() ||
			!*b.BlockPublicAcls || !*b.IgnorePublicAcls || !*b.BlockPublicPolicy || *b.RestrictPublicBuckets {
			t.Fatalf("unexpected payload: %#v (%v)", b, err)
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(""))}, nil
	})}
	if code, _, err := perform(o, client, "fixture"); code != 200 || err != nil {
		t.Fatalf("save failed: status %d, %v", code, err)
	}
	for _, body := range []string{
		`{"kind":"s3-write","path":"/other","block":{}}`,
		`{"kind":"s3-write","block":{"BlockPublicAcls":true,"IgnorePublicAcls":true,"BlockPublicPolicy":true}}`,
		`{"kind":"s3-read","block":{}}`,
	} {
		code := replyFor(strings.NewReader(body), client, func() (string, error) {
			t.Fatal("rejected operation reached token lookup")
			return "", nil
		}).Status
		if code != 400 {
			t.Fatalf("got %d, want 400", code)
		}
	}
}

func TestStorageListsOnlyExerciseBucket(t *testing.T) {
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		if r.Method != http.MethodGet || r.URL.String() != endpoint+"/" || r.Header.Get("X-Simulator-Service") != "s3" {
			t.Fatalf("unexpected request: %s %s", r.Method, r.URL)
		}
		body := "<ListAllMyBucketsResult><Buckets><Bucket><Name>other</Name></Bucket><Bucket><Name>" + exerciseBucket + "</Name></Bucket></Buckets></ListAllMyBucketsResult>"
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	code, data, err := perform(operation{Kind: "s3-list"}, client, "fixture")
	if code != 200 || err != nil || string(data) != `["`+exerciseBucket+`"]` {
		t.Fatalf("unexpected response: %d %s %v", code, data, err)
	}
}

func TestStorageListsOnlyTheSyntheticIncidentReport(t *testing.T) {
	client := &http.Client{Transport: tripFunc(func(r *http.Request) (*http.Response, error) {
		if r.Method != http.MethodGet || r.URL.Path != "/"+exerciseBucket ||
			r.URL.RawQuery != "list-type=2" {
			t.Fatalf("unexpected request: %s %s", r.Method, r.URL)
		}
		body := "<ListBucketResult><Contents><Key>unrelated.txt</Key></Contents>" +
			"<Contents><Key>incident-report.txt</Key></Contents></ListBucketResult>"
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}
	code, data, err := perform(operation{Kind: "s3-objects"}, client, "fixture")
	if code != 200 || err != nil || string(data) != `{"count":1,"names":["incident-report.txt"]}` {
		t.Fatalf("unexpected response: %d %s %v", code, data, err)
	}
}
