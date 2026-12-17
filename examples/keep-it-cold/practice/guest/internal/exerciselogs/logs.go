// Package exerciselogs publishes exercise observations to the same guest
// Simulator as the controller. It never forwards shell text or Lambda source.
package exerciselogs

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"time"
)

// ConsolePolicyResources returns exactly the group and two streams read by the participant console.
func ConsolePolicyResources(region string) (string, []string) {
	arn := "arn:aws:logs:" + region + ":000000000000:log-group:" + group
	return arn, []string{arn + ":log-stream:" + app, arn + ":log-stream:" + changes}
}

const (
	ARM64Region = "us-east-1"
	group       = "/tenkacloud/keep-it-cold"
	app         = "app.log"
	changes     = "aws-changes.log"
	maxResponse = 120 << 10
)

type Log struct {
	Client            *http.Client
	Token             string
	Region            string
	ReadableGuestLogs bool
}

var errLogs = errors.New("exercise logs unavailable")

func (l Log) call(action string, input any) ([]byte, error) {
	data, err := json.Marshal(input)
	if err != nil {
		return nil, errLogs
	}
	req, err := http.NewRequest(http.MethodPost, "http://127.0.0.1:4566/", bytes.NewReader(data))
	if err != nil {
		return nil, errLogs
	}
	if l.Token != "" {
		req.Header.Set("X-Simulator-Token", l.Token)
	}
	region := l.Region
	if region == "" {
		region = "ap-northeast-1"
	}
	req.Header.Set("X-Simulator-Region", region)
	req.Header.Set("X-Simulator-Service", "logs")
	req.Header.Set("X-Amz-Target", "Logs_20140328."+action)
	req.Header.Set("Content-Type", "application/x-amz-json-1.1")
	res, err := l.Client.Do(req)
	if err != nil {
		return nil, errLogs
	}
	defer res.Body.Close()
	body, err := io.ReadAll(io.LimitReader(res.Body, maxResponse+1))
	if err != nil || res.StatusCode != 200 || len(body) > maxResponse {
		return nil, errLogs
	}
	return body, nil
}

// Initialize only after the native fixture has been written. Each terminal log
// and its CloudWatch stream get the very same application or change record.
func (l Log) Initialize() error {
	_, err := l.call("CreateLogGroup", map[string]string{"logGroupName": group})
	if err != nil {
		return err
	}
	for _, stream := range []string{app, changes} {
		if _, err = l.call("CreateLogStream", map[string]string{"logGroupName": group, "logStreamName": stream}); err != nil {
			return err
		}
	}
	if err = l.write(app, true, "[training] setpoint changed to 70 C.", "[training] Inventory search disabled after a recorded SQL injection incident. Compare app/index.py with the deployed source in the Lambda console."); err != nil {
		return err
	}
	return l.write(changes, true, "[training] S3 incident-report.txt identifies the affected IAM key.", "[training] Check the bucket settings and the matching key status.")
}

func (l Log) Record(action string) error {
	switch action {
	case "cool":
		return l.write(app, false, "[SSM] setpoint changed to 4 C.")
	case "protect-storage":
		return l.write(changes, false, "[S3] Public access block enabled.")
	case "s3-settings-saved":
		return l.write(changes, false, "[S3] Bucket public access block settings saved.")
	case "key-status-saved":
		return l.write(changes, false, "[IAM] Access key status updated.")
	case "reopen":
		return l.write(changes, false, "[SSM] Mode changed to kitchen-service.")
	case "replace-source":
		return l.write(changes, false, "[Lambda] keep-it-cold-controller source updated.")
	}
	return errLogs
}

func (l Log) write(stream string, start bool, lines ...string) error {
	events := make([]map[string]any, 0, len(lines))
	var text bytes.Buffer
	for _, line := range lines {
		events = append(events, map[string]any{"timestamp": time.Now().UnixMilli(), "message": line})
		text.WriteString(line + "\n")
	}
	data, err := l.call("PutLogEvents", map[string]any{"logGroupName": group, "logStreamName": stream, "logEvents": events})
	var response map[string]json.RawMessage
	if err != nil || json.Unmarshal(data, &response) != nil || response == nil || response["rejectedLogEventsInfo"] != nil {
		return errLogs
	}
	path, mode := "/tmp/fridge/logs", os.FileMode(0600)
	if l.ReadableGuestLogs {
		// These streams hold fixed scenario messages, not credentials or code.
		// The simulator owns the directory; the player is a reader only.
		path, mode = "/var/lib/tenka-fridge-logs", 0644
	}
	dir, err := os.OpenRoot(path)
	if err != nil {
		return errLogs
	}
	defer dir.Close()
	flag := os.O_WRONLY | os.O_APPEND
	if start {
		flag = os.O_WRONLY | os.O_TRUNC | os.O_CREATE
	}
	f, err := dir.OpenFile(stream, flag, mode)
	if err != nil {
		return errLogs
	}
	_, err = f.Write(text.Bytes())
	return errors.Join(err, f.Close())
}

// Only these fixed queries are selectable from the browser. Never expose
// cursors, unrelated groups or unrelated streams through the practice mailbox.
func (l Log) Read(kind string) ([]byte, error) {
	switch kind {
	case "log-groups":
		data, err := l.call("DescribeLogGroups", map[string]any{"logGroupNamePrefix": group, "limit": 50})
		if err != nil {
			return nil, err
		}
		var page struct {
			Groups []struct {
				Name  string `json:"logGroupName"`
				Class string `json:"logGroupClass"`
				Size  int64  `json:"storedBytes"`
			} `json:"logGroups"`
		}
		if json.Unmarshal(data, &page) != nil {
			return nil, errLogs
		}
		for _, item := range page.Groups {
			if item.Name == group {
				return json.Marshal(map[string]any{"logGroups": []any{item}})
			}
		}
	case "log-streams":
		data, err := l.call("DescribeLogStreams", map[string]any{"logGroupName": group, "limit": 50})
		if err != nil {
			return nil, err
		}
		type stream struct {
			Name    string `json:"logStreamName"`
			Created int64  `json:"creationTime"`
			Last    int64  `json:"lastEventTimestamp"`
		}
		var page struct {
			Streams []stream `json:"logStreams"`
		}
		if json.Unmarshal(data, &page) != nil {
			return nil, errLogs
		}
		found := []stream{}
		for _, item := range page.Streams {
			if item.Name == app || item.Name == changes {
				found = append(found, item)
			}
		}
		if len(found) > 0 {
			return json.Marshal(map[string]any{"logStreams": found})
		}
	case "log-app", "log-changes":
		stream := app
		if kind == "log-changes" {
			stream = changes
		}
		data, err := l.call("GetLogEvents", map[string]any{"logGroupName": group, "logStreamName": stream, "limit": 100, "startFromHead": false})
		if err != nil {
			return nil, err
		}
		var page struct {
			Events []struct {
				Timestamp int64  `json:"timestamp"`
				Ingestion int64  `json:"ingestionTime"`
				Message   string `json:"message"`
			} `json:"events"`
		}
		if json.Unmarshal(data, &page) == nil && page.Events != nil && len(page.Events) <= 100 {
			return json.Marshal(page)
		}
	}
	return nil, errLogs
}
