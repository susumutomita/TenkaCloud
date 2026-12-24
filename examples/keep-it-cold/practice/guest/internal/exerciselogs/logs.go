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

// ConsolePolicyResources returns exactly the group and the streams read by the participant console.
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
	maxEvents   = 100
	// LookupEvents returns at most 50 events at once. Records are also ten times
	// longer than log lines, so this keeps every read within the response limit.
	maxRecords = 50
)

// The application log and the trail describe the same incident, so they share
// one timeline. All of it is over before the exercise starts.
const (
	replacedBefore    = 95 * time.Second
	heatedBefore      = 80 * time.Second
	maintenanceBefore = 30 * time.Second
)

type Log struct {
	Client            *http.Client
	Token             string
	Region            string
	ReadableGuestLogs bool
	directory         string // Tests only. Empty means the fixed guest directory.
}

var errLogs = errors.New("exercise logs unavailable")

func (l Log) region() string {
	if l.Region == "" {
		return "ap-northeast-1"
	}
	return l.Region
}

// native reports whether the Simulator of this edition keeps the event history
// itself. It is then the only trail: the logs get no second copy.
func (l Log) native() bool { return l.Region == ARM64Region }

func (l Log) call(action string, input any) ([]byte, error) {
	return l.post("/", "logs", "Logs_20140328."+action, input)
}

func (l Log) post(path, service, target string, input any) ([]byte, error) {
	data, err := json.Marshal(input)
	if err != nil {
		return nil, errLogs
	}
	req, err := http.NewRequest(http.MethodPost, "http://127.0.0.1:4566"+path, bytes.NewReader(data))
	if err != nil {
		return nil, errLogs
	}
	if l.Token != "" {
		req.Header.Set("X-Simulator-Token", l.Token)
	}
	req.Header.Set("X-Simulator-Region", l.region())
	if service != "" {
		req.Header.Set("X-Simulator-Service", service)
		req.Header.Set("X-Amz-Target", target)
		req.Header.Set("Content-Type", "application/x-amz-json-1.1")
	} else {
		req.Header.Set("Content-Type", "application/json")
	}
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

type entry struct {
	at   time.Time
	line string
}

// Initialize only after the native fixture has been written. Each terminal log
// and its CloudWatch stream get the very same records. They state what
// happened; what to do about it is for the player to decide.
func (l Log) Initialize(seed Seed) error {
	_, err := l.call("CreateLogGroup", map[string]string{"logGroupName": group})
	if err != nil {
		return err
	}
	streams := []string{app, changes, trail}
	if l.native() {
		streams = streams[:2]
	}
	for _, stream := range streams {
		if _, err = l.call("CreateLogStream", map[string]string{"logGroupName": group, "logStreamName": stream}); err != nil {
			return err
		}
	}
	now := time.Now()
	before := func(d time.Duration, line string) entry { return entry{now.Add(-d), line} }
	const normal = "[app] kitchen notice sent. Inventory search OK."
	if err = l.write(app, true,
		before(10*time.Minute, normal),
		before(5*time.Minute, normal),
		before(replacedBefore-3*time.Second, "[app] Inventory search failed: inventory-query-disabled."),
		before(heatedBefore, "[training] setpoint changed to 70 C."),
		before(heatedBefore-5*time.Second, "[app] kitchen notice failed: setpoint-outside-service-range."),
	); err != nil {
		return err
	}
	if err = l.write(changes, true,
		before(47*time.Minute, "[S3] Bucket public access block settings saved."),
		before(46*time.Minute, "[S3] incident-report.txt saved to the bucket."),
		before(replacedBefore, "[Lambda] keep-it-cold-controller source updated."),
		before(maintenanceBefore, "[SSM] Mode changed to maintenance."),
	); err != nil {
		return err
	}
	events := startingEvents(seed, now)
	if l.native() {
		return l.supply(events)
	}
	return l.writeTrail(true, events...)
}

// Change is one saved defensive action. Identifiers and settings only: it never
// carries source code, shell text or signing material.
type Change struct {
	Action   string
	KeyID    string
	Status   string
	Revision string
	Block    map[string]bool
}

func (l Log) Record(change Change) error {
	stream, line := changes, ""
	switch change.Action {
	case "cool":
		stream, line = app, "[SSM] setpoint changed to 4 C."
	case "protect-storage":
		line = "[S3] Public access block enabled."
	case "s3-settings-saved":
		line = "[S3] Bucket public access block settings saved."
	case "key-status-saved":
		line = "[IAM] Access key status updated."
	case "reopen":
		line = "[SSM] Mode changed to kitchen-service."
	case "replace-source":
		line = "[Lambda] keep-it-cold-controller source updated."
	default:
		return errLogs
	}
	now := time.Now()
	if l.native() {
		return l.write(stream, false, entry{now, line})
	}
	event, _ := change.event(now)
	return errors.Join(l.write(stream, false, entry{now, line}), l.writeTrail(false, event))
}

func (l Log) write(stream string, start bool, entries ...entry) error {
	events := make([]map[string]any, 0, len(entries))
	var text bytes.Buffer
	for _, e := range entries {
		events = append(events, map[string]any{"timestamp": e.at.UnixMilli(), "message": e.line})
		text.WriteString(e.line + "\n")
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
	if l.directory != "" {
		path = l.directory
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
			if item.Name == app || item.Name == changes || item.Name == trail {
				found = append(found, item)
			}
		}
		if len(found) > 0 {
			return json.Marshal(map[string]any{"logStreams": found})
		}
	case "log-app", "log-changes", "log-trail":
		if kind == "log-trail" && l.native() {
			return nil, errLogs
		}
		stream := map[string]string{"log-app": app, "log-changes": changes, "log-trail": trail}[kind]
		events, err := l.lines(stream)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"events": events})
	case "trail-events":
		if l.native() {
			return l.nativeEvents()
		}
		return l.Events()
	}
	return nil, errLogs
}

type logEvent struct {
	Timestamp int64  `json:"timestamp"`
	Ingestion int64  `json:"ingestionTime"`
	Message   string `json:"message"`
}

func (l Log) lines(stream string) ([]logEvent, error) {
	limit := maxEvents
	if stream == trail {
		limit = maxRecords
	}
	data, err := l.call("GetLogEvents", map[string]any{"logGroupName": group, "logStreamName": stream, "limit": limit, "startFromHead": false})
	if err != nil {
		return nil, err
	}
	var page struct {
		Events []logEvent `json:"events"`
	}
	if json.Unmarshal(data, &page) != nil || page.Events == nil || len(page.Events) > limit {
		return nil, errLogs
	}
	return page.Events, nil
}
