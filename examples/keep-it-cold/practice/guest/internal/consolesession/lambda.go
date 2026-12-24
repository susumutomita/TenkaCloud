package consolesession

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http"
	"regexp"
	"strings"
	"time"
)

const (
	practiceFunction  = "keep-it-cold-controller"
	practiceLambdaARN = "arn:aws:lambda:us-east-1:000000000000:function:" + practiceFunction
	lambdaCollection  = "/2015-03-31/functions"
	lambdaConfigPath  = lambdaCollection + "/" + practiceFunction + "/configuration"
	lambdaSourcePath  = "/_simulator/v1/lambda/" + practiceFunction + "/source"
	lambdaStarterSHA  = "7c7a202cd1ffa256a106e1f3d5e856c60d65575d2af3d456f5dc221273bde40f"
	lambdaRepairSHA   = "2d19df10b61fc00a0174a172fa8db6a4a71a56b1b069ee0572b1c7545d0df13e"
)

var lambdaRevision = regexp.MustCompile(`^[0-9a-f]{32}$`)

type lambdaResult struct {
	Status int `json:"status"`
	Data   any `json:"data"`
}

// Only fields used by the stock function list, details and inline editor.
// Never pass through the environment, unrecognized functions or raw errors.
type lambdaView struct {
	FunctionName, FunctionArn, Handler, Runtime, Role, LastModified, RevisionId string
	MemorySize, Timeout                                                         int
	Path                                                                        string `json:",omitempty"`
	Source                                                                      string `json:",omitempty"`
}

func (v lambdaView) valid(withSource bool) bool {
	_, err := time.Parse("2006-01-02T15:04:05.000-0700", v.LastModified)
	if err != nil || v.FunctionName != practiceFunction || v.FunctionArn != practiceLambdaARN ||
		v.Handler != "index.handler" || v.Runtime != "python3.12" || v.Role != "arn:aws:iam::000000000000:role/executor" ||
		v.MemorySize != 128 || v.Timeout != 30 || !lambdaRevision.MatchString(v.RevisionId) {
		return false
	}
	if !withSource {
		return v.Path == "" && v.Source == ""
	}
	return v.Path == "index.py" && (lambdaDigest(v.Source) == lambdaStarterSHA || lambdaDigest(v.Source) == lambdaRepairSHA)
}

func lambdaDigest(source string) string {
	sum := sha256.Sum256([]byte(source))
	return hex.EncodeToString(sum[:])
}

func (s *Session) practiceLambda(ctx context.Context, action, revision string) *lambdaResult {
	if s.identity != practicePrincipal || (action != "lambda-repair" && revision != "") {
		return nil
	}
	switch action {
	case "lambda-list", "lambda-configuration", "lambda-source":
	case "lambda-repair":
		if !lambdaRevision.MatchString(revision) {
			return nil
		}
	default:
		return nil
	}
	if !s.Active(ctx) {
		return nil
	}
	if action == "lambda-list" {
		var list struct {
			Functions  []lambdaView
			NextMarker string
		}
		if failure := s.callLambda(ctx, lambdaCollection, nil, &list); failure != nil {
			return failure
		}
		if list.NextMarker != "" {
			return nil // This fixture has a single page.
		}
		var found []lambdaView
		for _, item := range list.Functions {
			if item.FunctionName == practiceFunction && item.valid(false) {
				found = append(found, item)
			}
		}
		if len(found) != 1 {
			return nil
		}
		return &lambdaResult{200, struct{ Functions []lambdaView }{found}}
	}
	path := lambdaSourcePath
	if action == "lambda-configuration" {
		path = lambdaConfigPath
	}
	var current lambdaView
	if failure := s.callLambda(ctx, path, nil, &current); failure != nil {
		return failure
	}
	if !current.valid(path == lambdaSourcePath) {
		return nil
	}
	if action != "lambda-repair" {
		return &lambdaResult{200, current}
	}
	// Build the only allowed edit from the pinned, deployed starter. Neither
	// executable source nor an arbitrary API request can enter via the pipe.
	if current.RevisionId != revision || lambdaDigest(current.Source) != lambdaStarterSHA {
		return &lambdaResult{412, struct{}{}}
	}
	source := strings.Replace(current.Source, "    # query = (", "    query = (", 1)
	if lambdaDigest(source) != lambdaRepairSHA {
		return nil
	}
	body, err := json.Marshal(struct{ Source, RevisionId string }{source, revision})
	if err != nil {
		return nil
	}
	var updated, saved lambdaView
	if failure := s.callLambda(ctx, lambdaSourcePath, body, &updated); failure != nil {
		return failure
	}
	if !updated.valid(true) || updated.Source != source || updated.RevisionId == revision {
		return nil
	}
	// A successful PUT is not proof of persistence. A concurrent CLI update
	// must not be reported as this editor's deployment.
	if failure := s.callLambda(ctx, lambdaSourcePath, nil, &saved); failure != nil {
		return failure
	}
	if !saved.valid(true) || saved != updated {
		return nil
	}
	return &lambdaResult{200, saved}
}

func (s *Session) callLambda(ctx context.Context, path string, body []byte, dst any) *lambdaResult {
	method := http.MethodGet
	if body != nil {
		method = http.MethodPut
	}
	unavailable := &lambdaResult{502, struct{}{}}
	req, err := http.NewRequestWithContext(ctx, method, origin+path, bytes.NewReader(body))
	if err != nil {
		return unavailable
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("X-Simulator-Region", "us-east-1")
	if path != lambdaSourcePath {
		req.Header.Set("X-Simulator-Service", "lambda")
	}
	res, err := s.client.Do(req)
	if err != nil {
		return unavailable
	}
	defer res.Body.Close()
	switch res.StatusCode {
	case 401, 403, 404, 412:
		return &lambdaResult{res.StatusCode, struct{}{}}
	case 200:
		const limit = 128 << 10
		data, err := io.ReadAll(io.LimitReader(res.Body, limit+1))
		if err == nil && len(data) <= limit && json.Unmarshal(data, dst) == nil {
			return nil
		}
	}
	return unavailable
}
