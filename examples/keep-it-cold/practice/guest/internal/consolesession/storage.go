package consolesession

import (
	"context"
	"encoding/xml"
	"io"
	"net/http"
	"os"
	"strings"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

const practiceBucket = "tc-keep-it-cold-defense-browser-retained"
const storageBlockPath = "/" + practiceBucket + "?publicAccessBlock"
const blockingSettings = "<PublicAccessBlockConfiguration><BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>"

type storageResult struct {
	Status int    `json:"status"`
	Body   string `json:"body"`
}

// Browser commands cannot select a resource, supply arbitrary XML or use an
// operator credential. Native reads and hardening use the logged-in participant.
func practiceStorageRequest(action string) (method, path, body string) {
	switch action {
	case "storage-list":
		return http.MethodGet, "/", ""
	case "storage-objects":
		return http.MethodGet, "/" + practiceBucket + "?list-type=2&max-keys=1000", ""
	case "storage-incident-note":
		return http.MethodGet, "/" + practiceBucket + "/incident-report.txt", ""
	case "storage-block-read":
		return http.MethodGet, storageBlockPath, ""
	case "storage-block-enable":
		return http.MethodPut, storageBlockPath, blockingSettings
	default:
		return "", "", ""
	}
}

func (s *Session) practiceStorage(ctx context.Context, action string) *storageResult {
	method, path, body := practiceStorageRequest(action)
	if method == "" || s.identity != practicePrincipal || !s.Active(ctx) {
		return nil
	}
	req, err := http.NewRequestWithContext(ctx, method, origin+path, strings.NewReader(body))
	if err != nil {
		return nil
	}
	req.Header.Set("X-Simulator-Service", "s3")
	req.Header.Set("X-Simulator-Region", exerciselogs.ARM64Region)
	if body != "" {
		req.Header.Set("Content-Type", "application/xml")
	}
	resp, err := s.client.Do(req)
	if err != nil {
		return nil
	}
	defer resp.Body.Close()
	if action == "storage-block-enable" && (resp.StatusCode == 200 || resp.StatusCode == 204) {
		return &storageResult{Status: 204}
	}
	const limit = 96 << 10
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || len(data) > limit {
		return nil
	}
	if resp.StatusCode == 404 && action == "storage-block-read" {
		var native struct{ Code string }
		if xml.Unmarshal(data, &native) == nil && native.Code == "NoSuchPublicAccessBlockConfiguration" {
			return &storageResult{Status: 404, Body: "<Error><Code>NoSuchPublicAccessBlockConfiguration</Code></Error>"}
		}
	}
	if resp.StatusCode == 403 {
		return &storageResult{Status: 403, Body: "<Error><Code>AccessDenied</Code></Error>"}
	}
	if resp.StatusCode != 200 || method != http.MethodGet {
		return nil
	}
	if action == "storage-incident-note" {
		// The shared exercise record contains an inert ID, never signing
		// material. A replaced object is not permitted to become the note.
		record, err := os.Open(incidentevidence.RecordPath)
		if err != nil {
			return nil
		}
		defer record.Close()
		id, err := io.ReadAll(io.LimitReader(record, 25))
		if err != nil || !isSanitizedIncidentNote(id, data) {
			return nil
		}
		return &storageResult{Status: 200, Body: string(data)}
	}
	clean, ok := projectStorageXML(action, data)
	if !ok {
		return nil
	}
	return &storageResult{Status: 200, Body: clean}
}

func isSanitizedIncidentNote(id, body []byte) bool {
	keyID := string(id)
	return incidentevidence.ValidID.MatchString(keyID) && string(body) == incidentevidence.Report(keyID)
}

func projectStorageXML(action string, data []byte) (string, bool) {
	type bucket struct{ Name, BucketRegion, CreationDate string }
	type entry struct{ Key, LastModified, ETag, Size string }
	var value any
	switch action {
	case "storage-list":
		var p struct {
			XMLName xml.Name `xml:"ListAllMyBucketsResult"`
			Buckets []bucket `xml:"Buckets>Bucket"`
		}
		if xml.Unmarshal(data, &p) != nil {
			return "", false
		}
		kept := p.Buckets[:0]
		for _, row := range p.Buckets {
			if row.Name == practiceBucket && row.BucketRegion == exerciselogs.ARM64Region {
				kept = append(kept, row)
			}
		}
		p.Buckets, value = kept, &p
	case "storage-objects":
		var p struct {
			XMLName xml.Name `xml:"ListBucketResult"`
			Name    string
			Items   []entry `xml:"Contents"`
		}
		if xml.Unmarshal(data, &p) != nil || p.Name != practiceBucket {
			return "", false
		}
		// Show the exercise note's name only, not arbitrary stored object data.
		kept := p.Items[:0]
		for _, row := range p.Items {
			if row.Key == "incident-report.txt" {
				kept = append(kept, row)
			}
		}
		p.Items, value = kept, &p
	case "storage-block-read":
		var p struct {
			XMLName                                                                     xml.Name `xml:"PublicAccessBlockConfiguration"`
			BlockPublicAcls, IgnorePublicAcls, BlockPublicPolicy, RestrictPublicBuckets *bool
		}
		if xml.Unmarshal(data, &p) != nil || p.BlockPublicAcls == nil || p.IgnorePublicAcls == nil ||
			p.BlockPublicPolicy == nil || p.RestrictPublicBuckets == nil {
			return "", false
		}
		value = &p
	default:
		return "", false
	}
	out, err := xml.Marshal(value)
	return string(out), err == nil
}
