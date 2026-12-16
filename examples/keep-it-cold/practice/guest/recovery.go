package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
)

const (
	setpointName = "/tc-keep-it-cold-defense-browser/setpoint"
	modeName     = "/tc-keep-it-cold-defense-browser/operations-mode"
)

var errSnapshot = errors.New("invalid practice recovery snapshot")

type savedSource struct {
	Revision string `json:"RevisionId"`
	Source   string `json:"Source"`
}

func readSavedSource(client *http.Client, token string) (savedSource, error) {
	var s savedSource
	status, data, err := perform(operation{Kind: "source"}, client, token)
	if err != nil || status != 200 || json.Unmarshal(data, &s) != nil || !revision.MatchString(s.Revision) || len(s.Source) > maxMessage {
		return s, errSnapshot
	}
	hash := sha256.Sum256([]byte(s.Source))
	if !allowedSource(hex.EncodeToString(hash[:])) {
		return s, errSnapshot
	}
	return s, nil
}

// The HUD reads live device settings independently of Lambda source and revision.
func readSettings(client *http.Client, token string) (string, string, error) {
	args, _ := json.Marshal(struct{ Names []string }{[]string{setpointName, modeName}})
	req, err := http.NewRequest(http.MethodPost, endpoint+"/", bytes.NewReader(args))
	if err != nil {
		return "", "", errSnapshot
	}
	req.Header.Set("X-Simulator-Token", token)
	req.Header.Set("X-Amz-Target", "AmazonSSM.GetParameters")
	req.Header.Set("Content-Type", "application/x-amz-json-1.1")
	res, err := client.Do(req)
	if err != nil {
		return "", "", errSnapshot
	}
	defer res.Body.Close()
	data, err := io.ReadAll(io.LimitReader(res.Body, maxMessage+1))
	var ssm struct {
		Parameters        []struct{ Name, Value string }
		InvalidParameters []string
	}
	if err != nil || res.StatusCode != 200 || len(data) > maxMessage || json.Unmarshal(data, &ssm) != nil || len(ssm.Parameters) != 2 || len(ssm.InvalidParameters) != 0 {
		return "", "", errSnapshot
	}
	var setpoint, mode string
	for _, p := range ssm.Parameters {
		switch p.Name {
		case setpointName:
			setpoint = p.Value
		case modeName:
			mode = p.Value
		default:
			return "", "", errSnapshot
		}
	}
	if (setpoint != "4" && setpoint != "70") || (mode != "maintenance" && mode != "kitchen-service") {
		return "", "", errSnapshot
	}
	return setpoint, mode, nil
}

func currentSetpoint(client *http.Client, token string) (int, []byte, error) {
	setpoint, _, err := readSettings(client, token)
	if err != nil {
		return 502, nil, err
	}
	b, err := json.Marshal(struct{ Setpoint string }{setpoint})
	return 200, b, err
}

func recoverySnapshot(client *http.Client, token string) (int, []byte, error) {
	src, err := readSavedSource(client, token)
	if err != nil {
		return 502, nil, err
	}
	setpoint, mode, err := readSettings(client, token)
	if err != nil {
		return 502, nil, err
	}
	again, err := readSavedSource(client, token)
	if err != nil {
		return 502, nil, err
	}
	if src != again {
		return 409, nil, errSnapshot
	}
	b, err := json.Marshal(struct {
		savedSource
		Setpoint string `json:"Setpoint"`
		Mode     string `json:"Mode"`
	}{src, setpoint, mode})
	return 200, b, err
}
