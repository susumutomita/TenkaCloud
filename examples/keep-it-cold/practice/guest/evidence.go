package main

import (
	"encoding/json"
	"encoding/xml"
	"net/http"
	"net/url"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
)

type keyState struct {
	ID     string `json:"id"`
	Status string `json:"status"`
}

// evidence is a read-only copy of what the player can also open in the console.
// A part that could not be read stays null, so it never looks like "nothing there".
type evidence struct {
	Revision      *string            `json:"revision"`
	Setpoint      *string            `json:"setpoint"`
	Mode          *string            `json:"mode"`
	PublicAccess  *publicAccessBlock `json:"publicAccessBlock"`
	AccessKeys    []keyState         `json:"accessKeys"`
	ReportedKeyID *string            `json:"reportedKeyId"`
	App           json.RawMessage    `json:"app"`
	Changes       json.RawMessage    `json:"changes"`
	Trail         json.RawMessage    `json:"trail"`
}

func evidenceSnapshot(client *http.Client, token, region string) (int, []byte, error) {
	var e evidence
	if saved, err := readSavedSource(client, token); err == nil {
		e.Revision = &saved.Revision
	}
	if setpoint, mode, err := readSettings(client, token); err == nil {
		e.Setpoint, e.Mode = &setpoint, &mode
	}
	if block, err := readBucketSettings(client, token); err == nil {
		e.PublicAccess = block
	}
	if keys, err := readKeyStates(client, token); err == nil {
		e.AccessKeys = keys
	}
	if id, err := readIncidentKeyID(); err == nil {
		e.ReportedKeyID = &id
	}
	logs := exerciselogs.Log{Client: client, Token: token, Region: region}
	for kind, target := range map[string]*json.RawMessage{"log-app": &e.App, "log-changes": &e.Changes, "trail-events": &e.Trail} {
		if page, err := logs.Read(kind); err == nil {
			*target = page
		}
	}
	data, err := json.Marshal(e)
	if err != nil || len(data) > maxResponse {
		return 502, nil, errSnapshot
	}
	return 200, data, nil
}

func readBucketSettings(client *http.Client, token string) (*publicAccessBlock, error) {
	status, data, err := localXML(client, token, "s3", http.MethodGet, "/"+exerciseBucket+"?publicAccessBlock", nil)
	var block publicAccessBlock
	if err != nil || status != 200 || xml.Unmarshal(data, &block) != nil || !block.complete() {
		return nil, errSnapshot
	}
	return &block, nil
}

func readKeyStates(client *http.Client, token string) ([]keyState, error) {
	status, data, err := localXML(client, token, "iam", http.MethodPost, "/", url.Values{
		"Action": {"ListAccessKeys"}, "Version": {"2010-05-08"}, "UserName": {exerciseKeyOwner},
	})
	var page struct {
		XMLName xml.Name `xml:"ListAccessKeysResponse"`
		Result  *struct {
			Keys []struct {
				ID     string `xml:"AccessKeyId"`
				Status string
			} `xml:"AccessKeyMetadata>member"`
			Truncated bool `xml:"IsTruncated"`
		} `xml:"ListAccessKeysResult"`
	}
	if err != nil || status != 200 || xml.Unmarshal(data, &page) != nil || page.Result == nil || page.Result.Truncated {
		return nil, errSnapshot
	}
	keys := make([]keyState, 0, len(page.Result.Keys))
	for _, key := range page.Result.Keys {
		keys = append(keys, keyState(key))
	}
	return keys, nil
}
