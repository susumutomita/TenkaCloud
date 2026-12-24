package main

import (
	"bytes"
	"encoding/json"
	"encoding/xml"
	"io"
	"net/http"
	"os"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

type publicAccessBlock struct {
	XMLName               xml.Name `xml:"PublicAccessBlockConfiguration" json:"-"`
	BlockPublicAcls       *bool
	IgnorePublicAcls      *bool
	BlockPublicPolicy     *bool
	RestrictPublicBuckets *bool
}

func (b *publicAccessBlock) complete() bool {
	return b != nil && b.BlockPublicAcls != nil && b.IgnorePublicAcls != nil &&
		b.BlockPublicPolicy != nil && b.RestrictPublicBuckets != nil
}

func (b *publicAccessBlock) values() map[string]bool {
	return map[string]bool{
		"BlockPublicAcls": *b.BlockPublicAcls, "IgnorePublicAcls": *b.IgnorePublicAcls,
		"BlockPublicPolicy": *b.BlockPublicPolicy, "RestrictPublicBuckets": *b.RestrictPublicBuckets,
	}
}

func (b *publicAccessBlock) allBlocked() bool {
	return b.complete() && *b.BlockPublicAcls && *b.IgnorePublicAcls &&
		*b.BlockPublicPolicy && *b.RestrictPublicBuckets
}

func storageRequest(o operation) (method, path string, body []byte, ok bool, err error) {
	const bucket = "/" + exerciseBucket
	switch o.Kind {
	case "s3-incident":
		method, path = http.MethodGet, bucket+"/incident-report.txt"
	case "s3-list":
		method, path = http.MethodGet, "/"
	case "s3-objects":
		method, path = http.MethodGet, bucket+"?list-type=2"
	case "s3-read":
		method, path = http.MethodGet, bucket+"?publicAccessBlock"
	case "s3-write":
		method, path = http.MethodPut, bucket+"?publicAccessBlock"
		if !o.Block.complete() {
			return "", "", nil, true, errOperation
		}
		body, err = xml.Marshal(o.Block)
	default:
		return "", "", nil, false, nil
	}
	if o.Revision != "" || o.Source != "" || (o.Kind != "s3-write" && o.Block != nil) {
		return "", "", nil, true, errOperation
	}
	return method, path, body, true, err
}

// Only fixed S3 control-plane operations against the exercise bucket cross
// this bridge, plus the exact synthetic incident note. No arbitrary object reads.
func performStorage(o operation, client *http.Client, token, method, path string, body []byte) (int, []byte, error) {
	req, err := http.NewRequest(method, endpoint+path, bytes.NewReader(body))
	if err != nil {
		return 500, nil, errOperation
	}
	req.Header.Set("X-Simulator-Token", token)
	req.Header.Set("X-Simulator-Service", "s3")
	if method == http.MethodPut {
		req.Header.Set("Content-Type", "application/xml")
	}
	response, err := client.Do(req)
	if err != nil {
		return 502, nil, errSnapshot
	}
	defer response.Body.Close()
	data, err := io.ReadAll(io.LimitReader(response.Body, maxResponse+1))
	if err != nil || len(data) > maxResponse {
		return 502, nil, errSnapshot
	}
	if o.Kind == "s3-read" && response.StatusCode == 404 {
		var message struct {
			XMLName xml.Name `xml:"Error"`
			Code    string
		}
		if xml.Unmarshal(data, &message) == nil && message.Code == "NoSuchPublicAccessBlockConfiguration" {
			return 404, []byte(`{"code":"NoSuchPublicAccessBlockConfiguration"}`), nil
		}
	}
	if o.Kind == "s3-write" && (response.StatusCode == 200 || response.StatusCode == 204) {
		action := "s3-settings-saved"
		if o.Block.allBlocked() {
			action = "protect-storage"
		}
		if err := (exerciselogs.Log{Client: client, Token: token}).Record(exerciselogs.Change{Action: action, Block: o.Block.values()}); err != nil {
			_, _ = os.Stderr.WriteString("S3 settings saved; exercise log delivery failed.\n")
		}
		return response.StatusCode, []byte("null"), nil
	}
	if response.StatusCode != 200 {
		return response.StatusCode, nil, errSnapshot
	}
	var result any
	switch o.Kind {
	case "s3-list":
		var list struct {
			XMLName xml.Name `xml:"ListAllMyBucketsResult"`
			Names   []string `xml:"Buckets>Bucket>Name"`
		}
		if xml.Unmarshal(data, &list) != nil {
			return 502, nil, errSnapshot
		}
		names := []string{}
		for _, name := range list.Names {
			if name == exerciseBucket {
				names = append(names, name)
				break
			}
		}
		result = names
	case "s3-objects":
		var list struct {
			XMLName xml.Name `xml:"ListBucketResult"`
			Keys    []string `xml:"Contents>Key"`
		}
		if xml.Unmarshal(data, &list) != nil {
			return 502, nil, errSnapshot
		}
		// Only the exact name of the synthetic incident record may cross the bridge.
		names := []string{}
		for _, key := range list.Keys {
			if key == "incident-report.txt" {
				names = append(names, key)
				break
			}
		}
		result = map[string]any{"count": len(names), "names": names}
	case "s3-incident":
		id, err := readIncidentKeyID()
		if err != nil || string(data) != incidentevidence.Report(id) {
			return 502, nil, errSnapshot
		}
		result = string(data)
	case "s3-read":
		var settings publicAccessBlock
		if xml.Unmarshal(data, &settings) != nil || !settings.complete() {
			return 502, nil, errSnapshot
		}
		result = string(data)
	default:
		return 502, nil, errSnapshot
	}
	encoded, err := json.Marshal(result)
	return 200, encoded, err
}
