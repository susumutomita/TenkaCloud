package main

import (
	"encoding/json"
	"encoding/xml"
	"io"
	"net/http"
	"net/url"
	"os"
	"strings"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

const (
	exerciseBucket   = "tc-keep-it-cold-defense-browser-retained"
	exerciseKeyOwner = incidentevidence.Owner
)

func localXML(client *http.Client, token, service, method, path string, values url.Values) (int, []byte, error) {
	req, err := http.NewRequest(method, endpoint+path, strings.NewReader(values.Encode()))
	if err != nil {
		return 500, nil, errSnapshot
	}
	req.Header.Set("X-Simulator-Token", token)
	req.Header.Set("X-Simulator-Service", service)
	if method == http.MethodPost {
		req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	}
	resp, err := client.Do(req)
	if err != nil {
		return 502, nil, errSnapshot
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxMessage+1))
	if err != nil || len(data) > maxMessage {
		return 502, nil, errSnapshot
	}
	return resp.StatusCode, data, nil
}

func readBucketBlock(client *http.Client, token string) (bool, error) {
	status, b, err := localXML(client, token, "s3", "GET", "/"+exerciseBucket+"?publicAccessBlock", nil)
	if err != nil {
		return false, err
	}
	if status == 404 {
		var msg struct {
			XMLName xml.Name `xml:"Error"`
			Code    string
		}
		if xml.Unmarshal(b, &msg) == nil && msg.Code == "NoSuchPublicAccessBlockConfiguration" {
			return false, nil
		}
	}
	var c struct {
		XMLName                                                                     xml.Name `xml:"PublicAccessBlockConfiguration"`
		BlockPublicAcls, BlockPublicPolicy, IgnorePublicAcls, RestrictPublicBuckets bool
	}
	if status != 200 || xml.Unmarshal(b, &c) != nil {
		return false, errSnapshot
	}
	return c.BlockPublicAcls && c.BlockPublicPolicy && c.IgnorePublicAcls && c.RestrictPublicBuckets, nil
}

var readIncidentKeyID = func() (string, error) {
	b, err := os.ReadFile(incidentevidence.RecordPath)
	if err != nil || !incidentevidence.ValidID.Match(b) {
		return "", errSnapshot
	}
	return string(b), nil
}

type storageReadback struct {
	PublicAccessBlocked bool `json:"publicAccessBlocked"`
}

type permissionReadback struct {
	IncidentKeyInactive bool `json:"incidentKeyInactive"`
}

func defenseReadback(client *http.Client, token string) (int, []byte, error) {
	id, err := readIncidentKeyID()
	if err != nil {
		return defenseReadbackForKey(client, token, "")
	}
	return defenseReadbackForKey(client, token, id)
}

func defenseReadbackForKey(client *http.Client, token, id string) (int, []byte, error) {
	var evidence struct {
		Storage     *storageReadback    `json:"storage,omitempty"`
		Permissions *permissionReadback `json:"permissions,omitempty"`
	}
	if blocked, err := readBucketBlock(client, token); err == nil {
		evidence.Storage = &storageReadback{PublicAccessBlocked: blocked}
	}
	if incidentevidence.ValidID.MatchString(id) {
		if inactive, err := accessKeyInactive(client, token, exerciseKeyOwner, id); err == nil {
			evidence.Permissions = &permissionReadback{IncidentKeyInactive: inactive}
		}
	}
	if evidence.Storage == nil && evidence.Permissions == nil {
		return 502, nil, errSnapshot
	}
	b, err := json.Marshal(evidence)
	return 200, b, err
}
