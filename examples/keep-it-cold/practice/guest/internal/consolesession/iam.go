package consolesession

import (
	"bytes"
	"context"
	"encoding/xml"
	"io"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"strings"
	"syscall"
	"time"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

const (
	practiceIAMUserARN = "arn:aws:iam::000000000000:user/" + incidentevidence.Owner
	practiceRoleARN    = "arn:aws:iam::000000000000:role/executor"
	// Only this seeded Lambda trust document is exposed to the stock role list.
	practiceRoleTrust = `{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}`
)

type iamResult struct {
	Status int    `json:"status"`
	XML    string `json:"xml"`
}

func iamFailure(status int) *iamResult {
	if status != http.StatusForbidden {
		return nil
	}
	return &iamResult{Status: http.StatusForbidden, XML: "<Error><Code>AccessDenied</Code></Error>"}
}

// Read only the 20-byte identifier written before the shell is available.
// The participant cannot substitute a symlink, pipe or an owned replacement
// under /tmp for the private simhost record.
func matchesIncidentRecord(path, id string) bool {
	if !incidentevidence.ValidID.MatchString(id) {
		return false
	}
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return false
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Mode().Perm() != 0600 || info.Size() != int64(len(id)) {
		return false
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || int(stat.Uid) != os.Geteuid() || stat.Nlink != 1 {
		return false
	}
	data, err := io.ReadAll(io.LimitReader(f, int64(len(id)+1)))
	return err == nil && string(data) == id
}

func (s *Session) practiceIAM(ctx context.Context, action string) *iamResult {
	return s.iamForRecord(ctx, action, incidentevidence.RecordPath)
}

func (s *Session) iamForRecord(ctx context.Context, action, recordPath string) *iamResult {
	if s.identity != practicePrincipal || !s.Active(ctx) {
		return nil
	}
	switch action {
	case "iam-roles":
		var page iamRoles
		if status := s.callIAM(ctx, "ListRoles", url.Values{"MaxItems": {"100"}}, &page); status != http.StatusOK {
			return iamFailure(status)
		}
		if !page.restrict() {
			return nil
		}
		return iamXML(page)
	case "iam-users":
		var page iamUsers
		if status := s.callIAM(ctx, "ListUsers", url.Values{"MaxItems": {"100"}}, &page); status != http.StatusOK {
			return iamFailure(status)
		}
		if !page.restrict() {
			return nil
		}
		return iamXML(page)
	case "iam-keys":
		keys, refusal := s.listIAMKeys(ctx)
		if keys == nil {
			return refusal
		}
		return iamXML(keys)
	}
	id, ok := strings.CutPrefix(action, "iam-deactivate:")
	if !ok || !incidentevidence.ValidID.MatchString(id) {
		return nil
	}
	if !matchesIncidentRecord(recordPath, id) {
		return iamFailure(http.StatusForbidden)
	}
	var updated struct {
		XMLName   xml.Name `xml:"https://iam.amazonaws.com/doc/2010-05-08/ UpdateAccessKeyResponse"`
		RequestID string   `xml:"ResponseMetadata>RequestId"`
	}
	fields := url.Values{"UserName": {incidentevidence.Owner}, "AccessKeyId": {id}, "Status": {"Inactive"}}
	if status := s.callIAM(ctx, "UpdateAccessKey", fields, &updated); status != http.StatusOK {
		return iamFailure(status)
	}
	if updated.RequestID == "" {
		return nil
	}
	// A successful write alone is not evidence. Check the exact stored key,
	// not a sibling key belonging to the same synthetic user.
	keys, refusal := s.listIAMKeys(ctx)
	if keys == nil {
		return refusal
	}
	for _, item := range keys.Items {
		if item.AccessKeyId == id && item.Status == "Inactive" {
			return iamXML(struct{ XMLName xml.Name }{updated.XMLName})
		}
	}
	return nil
}

func (s *Session) callIAM(ctx context.Context, action string, form url.Values, target any) int {
	form.Set("Action", action)
	form.Set("Version", "2010-05-08")
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, origin+"/", strings.NewReader(form.Encode()))
	if err != nil {
		return 0
	}
	req.Header.Set("X-Simulator-Service", "iam")
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	resp, err := s.client.Do(req)
	if err != nil {
		return 0
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return resp.StatusCode
	}
	if resp.Header.Get("X-Simulator-IAM-Decision") != "allowed" {
		return 0
	}
	const limit = 64 << 10
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || len(data) > limit {
		return 0
	}
	decoder := xml.NewDecoder(bytes.NewReader(data))
	if decoder.Decode(target) != nil || len(bytes.TrimSpace(data[decoder.InputOffset():])) != 0 {
		return 0
	}
	return http.StatusOK
}

func iamXML(page any) *iamResult {
	raw, err := xml.Marshal(page)
	if err != nil {
		return nil
	}
	return &iamResult{Status: http.StatusOK, XML: string(raw)}
}

type iamUsers struct {
	XMLName   xml.Name                         `xml:"https://iam.amazonaws.com/doc/2010-05-08/ ListUsersResponse"`
	Items     []struct{ UserName, Arn string } `xml:"ListUsersResult>Users>member"`
	Truncated string                           `xml:"ListUsersResult>IsTruncated"`
}

func (page *iamUsers) restrict() bool {
	kept := page.Items[:0]
	for _, row := range page.Items {
		if row.UserName == incidentevidence.Owner && row.Arn == practiceIAMUserARN {
			kept = append(kept, row)
		}
	}
	page.Items = kept
	return len(kept) == 1 && page.Truncated == "false"
}

type iamRoles struct {
	XMLName xml.Name `xml:"https://iam.amazonaws.com/doc/2010-05-08/ ListRolesResponse"`
	Items   []struct {
		RoleName, RoleId, Arn, CreateDate, AssumeRolePolicyDocument string
		MaxSessionDuration                                          int
	} `xml:"ListRolesResult>Roles>member"`
	Truncated string `xml:"ListRolesResult>IsTruncated"`
}

var practiceRoleID = regexp.MustCompile(`^AROA[A-F0-9]{16}$`)

func (page *iamRoles) restrict() bool {
	kept := page.Items[:0]
	for _, row := range page.Items {
		if row.RoleName != "executor" || row.Arn != practiceRoleARN {
			continue
		}
		trust, err := url.PathUnescape(row.AssumeRolePolicyDocument)
		if err != nil || trust != practiceRoleTrust || !practiceRoleID.MatchString(row.RoleId) || row.MaxSessionDuration != 3600 {
			return false
		}
		if _, err := time.Parse(time.RFC3339, row.CreateDate); err != nil {
			return false
		}
		kept = append(kept, row)
	}
	page.Items = kept
	return len(kept) == 1 && page.Truncated == "false"
}

type iamKeys struct {
	XMLName   xml.Name                                                     `xml:"https://iam.amazonaws.com/doc/2010-05-08/ ListAccessKeysResponse"`
	Items     []struct{ UserName, AccessKeyId, Status, CreateDate string } `xml:"ListAccessKeysResult>AccessKeyMetadata>member"`
	Truncated string                                                       `xml:"ListAccessKeysResult>IsTruncated"`
}

func (s *Session) listIAMKeys(ctx context.Context) (*iamKeys, *iamResult) {
	var page iamKeys
	fields := url.Values{"UserName": {incidentevidence.Owner}, "MaxItems": {"100"}}
	if status := s.callIAM(ctx, "ListAccessKeys", fields, &page); status != http.StatusOK {
		return nil, iamFailure(status)
	}
	if page.Truncated != "false" || len(page.Items) == 0 || len(page.Items) > 2 {
		return nil, nil
	}
	seen := map[string]bool{}
	for _, item := range page.Items {
		if item.UserName != incidentevidence.Owner || !incidentevidence.ValidID.MatchString(item.AccessKeyId) ||
			seen[item.AccessKeyId] || (item.Status != "Active" && item.Status != "Inactive") {
			return nil, nil
		}
		if _, err := time.Parse(time.RFC3339, item.CreateDate); err != nil {
			return nil, nil
		}
		seen[item.AccessKeyId] = true
	}
	return &page, nil
}
