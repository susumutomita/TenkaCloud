package main

import (
	"encoding/xml"
	"net/http"
	"net/url"
)

// accessKeyInactive verifies read-only IAM evidence for a single known key ID.
// The exercise may reference a synthetic key ID, not a secret or a credential
// capable of signing a request. An absent key is not evidence of deactivation.
func accessKeyInactive(client *http.Client, token, userName, keyID string) (bool, error) {
	if userName == "" || keyID == "" {
		return false, errSnapshot
	}
	values := url.Values{
		"Action": {"ListAccessKeys"}, "Version": {"2010-05-08"}, "UserName": {userName},
	}
	seen := make(map[string]bool)
	matched, inactive := false, false
	for range 10 {
		code, body, err := localXML(client, token, "iam", "POST", "/", values)
		if err != nil || code != http.StatusOK {
			return false, errSnapshot
		}
		var page struct {
			XMLName xml.Name `xml:"ListAccessKeysResponse"`
			Result  *struct {
				Keys []struct {
					UserName    string
					AccessKeyID string `xml:"AccessKeyId"`
					Status      string
				} `xml:"AccessKeyMetadata>member"`
				Truncated *bool `xml:"IsTruncated"`
				Marker    string
			} `xml:"ListAccessKeysResult"`
		}
		if xml.Unmarshal(body, &page) != nil || page.Result == nil || page.Result.Truncated == nil {
			return false, errSnapshot
		}
		for _, key := range page.Result.Keys {
			if key.AccessKeyID != keyID {
				continue
			}
			if matched || key.UserName != userName || (key.Status != "Active" && key.Status != "Inactive") {
				return false, errSnapshot
			}
			matched, inactive = true, key.Status == "Inactive"
		}
		if !*page.Result.Truncated {
			return matched && inactive, nil
		}
		marker := page.Result.Marker
		if marker == "" || seen[marker] {
			return false, errSnapshot
		}
		seen[marker] = true
		values.Set("Marker", marker)
	}
	return false, errSnapshot
}
