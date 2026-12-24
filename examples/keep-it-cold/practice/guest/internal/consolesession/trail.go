package consolesession

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"regexp"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
)

// trailLookup is one page of the event history: at most one attribute, as
// LookupEvents allows, and the token of the page before it.
type trailLookup struct {
	Key   string `json:"key"`
	Value string `json:"value"`
	Token string `json:"token"`
}

type trailResult struct {
	Status int             `json:"status"`
	Data   json.RawMessage `json:"data"`
}

var (
	lookupKey   = regexp.MustCompile(`^(EventName|EventSource|ReadOnly|Username|EventId|AccessKeyId)$`)
	lookupValue = regexp.MustCompile(`^[ -~]{1,256}$`)
	lookupToken = regexp.MustCompile(`^[A-Za-z0-9_.=-]{0,512}$`)
)

func (q trailLookup) input() (map[string]any, bool) {
	input := map[string]any{}
	if q.Key != "" || q.Value != "" {
		if !lookupKey.MatchString(q.Key) || !lookupValue.MatchString(q.Value) {
			return nil, false
		}
		input["LookupAttributes"] = []map[string]string{{"AttributeKey": q.Key, "AttributeValue": q.Value}}
	}
	if q.Token != "" {
		input["NextToken"] = q.Token
	}
	return input, lookupToken.MatchString(q.Token)
}

// practiceTrail reads the Simulator's own event history as the signed-in
// participant. It is the history that the AWS CLI in the terminal reads.
func (s *Session) practiceTrail(ctx context.Context, q trailLookup) *trailResult {
	input, ok := q.input()
	if !ok || s.identity != practicePrincipal || !s.Active(ctx) {
		return nil
	}
	body, err := json.Marshal(input)
	if err != nil {
		return nil
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, origin+"/", bytes.NewReader(body))
	if err != nil {
		return nil
	}
	req.Header.Set("Content-Type", "application/x-amz-json-1.1")
	req.Header.Set("X-Amz-Target", exerciselogs.LookupTarget)
	req.Header.Set("X-Simulator-Service", "cloudtrail")
	req.Header.Set("X-Simulator-Region", exerciselogs.ARM64Region)
	resp, err := s.client.Do(req)
	if err != nil {
		return nil
	}
	defer resp.Body.Close()
	const limit = 192 << 10
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || len(data) > limit {
		return nil
	}
	switch resp.StatusCode {
	case http.StatusOK:
		var page struct{ Events []json.RawMessage }
		if json.Unmarshal(data, &page) != nil || page.Events == nil {
			return nil
		}
		return &trailResult{http.StatusOK, data}
	case http.StatusBadRequest, http.StatusUnauthorized, http.StatusForbidden:
		return &trailResult{resp.StatusCode, json.RawMessage("{}")}
	}
	return nil
}
