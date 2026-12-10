package main

import (
	"encoding/json"
	"encoding/xml"
	"io"
	"net/http"
	"net/url"
	"strings"
)

const (
	exerciseBucket  = "tc-keep-it-cold-defense-browser-retained"
	exerciseOpsRole = "tc-keep-it-cold-operations"
	exerciseGrant   = "practice-temporary-grant"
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

func readEmergencyGrant(client *http.Client, token string) (bool, error) {
	status, b, err := localXML(client, token, "iam", "POST", "/", url.Values{
		"Action": {"ListRolePolicies"}, "Version": {"2010-05-08"}, "RoleName": {exerciseOpsRole},
	})
	if err != nil || status != 200 {
		return false, errSnapshot
	}
	var c struct {
		XMLName xml.Name `xml:"ListRolePoliciesResponse"`
		Result  *struct {
			Names     []string `xml:"PolicyNames>member"`
			Truncated *bool    `xml:"IsTruncated"`
		} `xml:"ListRolePoliciesResult"`
	}
	if xml.Unmarshal(b, &c) != nil || c.Result == nil || c.Result.Truncated == nil || *c.Result.Truncated {
		return false, errSnapshot
	}
	for _, n := range c.Result.Names {
		if n == exerciseGrant {
			return true, nil
		}
	}
	return false, nil
}

func defenseReadback(client *http.Client, token string) (int, []byte, error) {
	blocked, err := readBucketBlock(client, token)
	if err != nil {
		return 502, nil, err
	}
	active, err := readEmergencyGrant(client, token)
	if err != nil {
		return 502, nil, err
	}
	var evidence struct {
		Storage struct {
			PublicAccessBlocked bool `json:"publicAccessBlocked"`
		} `json:"storage"`
		Permissions struct {
			EmergencyGrantActive bool `json:"emergencyGrantActive"`
		} `json:"permissions"`
	}
	evidence.Storage.PublicAccessBlocked = blocked
	evidence.Permissions.EmergencyGrantActive = active
	b, err := json.Marshal(evidence)
	return 200, b, err
}
