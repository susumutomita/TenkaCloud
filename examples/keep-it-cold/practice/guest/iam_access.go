package main

import (
	"encoding/json"
	"net/http"
	"net/url"
	"os"
	"regexp"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

var iamMarker = regexp.MustCompile(`^[A-Za-z0-9_-]{1,256}$`)

type iamAccessOperation struct {
	UserName string `json:"userName,omitempty"`
	KeyID    string `json:"keyId,omitempty"`
	Status   string `json:"status,omitempty"`
	Marker   string `json:"marker,omitempty"`
}

func iamAccessQuery(o operation) (url.Values, bool, error) {
	var action string
	switch o.Kind {
	case "iam-list-users":
		action = "ListUsers"
	case "iam-list-keys":
		action = "ListAccessKeys"
	case "iam-update-key":
		action = "UpdateAccessKey"
	default:
		return nil, o.IAM != nil, errOperation
	}
	if o.IAM == nil || o.Block != nil || o.Source != "" || o.Revision != "" {
		return nil, true, errOperation
	}
	in := o.IAM
	q := url.Values{"Action": {action}, "Version": {"2010-05-08"}}
	if action == "ListUsers" && in.UserName != "" || action != "ListUsers" && in.UserName != incidentevidence.Owner {
		return nil, true, errOperation
	}
	if in.UserName != "" {
		q.Set("UserName", in.UserName)
	}
	if action == "UpdateAccessKey" {
		if in.Marker != "" || !incidentevidence.ValidID.MatchString(in.KeyID) ||
			(in.Status != "Inactive" && in.Status != "Active") {
			return nil, true, errOperation
		}
		q.Set("AccessKeyId", in.KeyID)
		q.Set("Status", in.Status)
	} else {
		if in.KeyID != "" || in.Status != "" || in.Marker != "" && !iamMarker.MatchString(in.Marker) {
			return nil, true, errOperation
		}
		q.Set("MaxItems", "100")
		if in.Marker != "" {
			q.Set("Marker", in.Marker)
		}
	}
	return q, true, nil
}

func performIAMAccess(client *http.Client, token string, q url.Values) (int, []byte, error) {
	code, xmlBody, err := localXML(client, token, "iam", "POST", "/", q)
	if err != nil {
		return code, nil, err
	}
	if code == http.StatusOK && q.Get("Action") == "UpdateAccessKey" {
		if err := (exerciselogs.Log{Client: client, Token: token}).Record(exerciselogs.Change{
			Action: "key-status-saved", KeyID: q.Get("AccessKeyId"), Status: q.Get("Status"),
		}); err != nil {
			_, _ = os.Stderr.WriteString("IAM status saved; exercise log delivery failed.\n")
		}
	}
	data, err := json.Marshal(string(xmlBody))
	return code, data, err
}
