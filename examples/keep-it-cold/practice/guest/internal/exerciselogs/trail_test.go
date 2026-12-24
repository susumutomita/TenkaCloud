package exerciselogs

import (
	"encoding/json"
	"io"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

const (
	incidentKey = "SIMK0123456789ABCDEF"
	routineKey  = "SIMKFEDCBA9876543210"
)

// memoryLogs is the Logs API as this package uses it.
type memoryLogs struct {
	streams map[string][]logEvent
	broken  bool
}

func (m *memoryLogs) log(t *testing.T) Log {
	t.Helper()
	m.streams = map[string][]logEvent{}
	return Log{directory: t.TempDir(), Client: &http.Client{Transport: roundTrip(func(r *http.Request) (*http.Response, error) {
		var q struct {
			Stream string     `json:"logStreamName"`
			Events []logEvent `json:"logEvents"`
			Limit  int        `json:"limit"`
		}
		if json.NewDecoder(r.Body).Decode(&q) != nil {
			t.Error("unreadable request")
		}
		body := "{}"
		if strings.HasSuffix(r.Header.Get("X-Amz-Target"), ".PutLogEvents") {
			m.streams[q.Stream] = append(m.streams[q.Stream], q.Events...)
		}
		if strings.HasSuffix(r.Header.Get("X-Amz-Target"), ".GetLogEvents") {
			events := m.streams[q.Stream]
			if len(events) > q.Limit {
				events = events[len(events)-q.Limit:]
			}
			data, _ := json.Marshal(map[string]any{"events": events})
			body = string(data)
		}
		status := 200
		if m.broken {
			status = 503
		}
		return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(body))}, nil
	})}}
}

func records(t *testing.T, events []logEvent) []record {
	t.Helper()
	out := make([]record, len(events))
	for i, e := range events {
		if err := json.Unmarshal([]byte(e.Message), &out[i]); err != nil {
			t.Fatal(err)
		}
		if at, err := time.Parse(time.RFC3339, out[i].EventTime); err != nil || at.Unix() != e.Timestamp/1000 {
			t.Fatalf("the record time differs from its log time: %s %d", out[i].EventTime, e.Timestamp)
		}
	}
	return out
}

func TestTrailStartsWithOneIncidentAmongOrdinaryWork(t *testing.T) {
	var store memoryLogs
	l := store.log(t)
	if err := l.Initialize(Seed{incidentKey, routineKey, "revision-1"}); err != nil {
		t.Fatal(err)
	}
	seeded := records(t, store.streams[trail])
	var suspect []string
	others := 0
	documentation := []netip.Prefix{
		netip.MustParsePrefix("192.0.2.0/24"), netip.MustParsePrefix("198.51.100.0/24"), netip.MustParsePrefix("203.0.113.0/24"),
	}
	for i, r := range seeded {
		if !r.ManagementEvent || r.EventCategory != "Management" || r.EventName == "GetObject" || r.AWSRegion != "ap-northeast-1" {
			t.Fatalf("not a management event of this Region: %+v", r)
		}
		address, reserved := netip.MustParseAddr(r.SourceIPAddress), false
		for _, prefix := range documentation {
			reserved = reserved || prefix.Contains(address)
		}
		if !reserved {
			t.Fatalf("%s could belong to a real host", r.SourceIPAddress)
		}
		if i > 0 && r.EventTime < seeded[i-1].EventTime {
			t.Fatal("the seeded events are not in time order")
		}
		switch r.UserIdentity.AccessKeyID {
		case incidentKey:
			suspect = append(suspect, r.EventName)
		case routineKey:
			others++
		}
	}
	if strings.Join(suspect, " ") != "UpdateFunctionCode20150331v2 PutParameter" || others != 1 {
		t.Fatalf("incident key: %v, other key: %d", suspect, others)
	}
	if first := seeded[0]; first.EventName != "UpdateFunctionCode20150331v2" || first.UserIdentity.AccessKeyID != "" {
		t.Fatal("the same function needs an ordinary deployment to tell apart")
	}
	if seeded[2].ResponseElements["revisionId"] != "revision-1" {
		t.Fatal("the suspicious update must name the revision that is running")
	}
	// The setpoint changes at the same second in the application log and in the trail.
	heated := ""
	for _, e := range store.streams[app] {
		if strings.Contains(e.Message, "70 C") {
			heated = time.UnixMilli(e.Timestamp).UTC().Format(time.RFC3339)
		}
	}
	if seeded[3].RequestParameters["name"] != setpointName || seeded[3].EventTime != heated {
		t.Fatalf("the trail says %s, the application log %s", seeded[3].EventTime, heated)
	}
	for stream, events := range store.streams {
		text, err := os.ReadFile(filepath.Join(l.directory, stream))
		if err != nil {
			t.Fatal(err)
		}
		lines := strings.Split(strings.TrimSpace(string(text)), "\n")
		if len(lines) != len(events) {
			t.Fatalf("%s: terminal has %d records, the console %d", stream, len(lines), len(events))
		}
		for i, e := range events {
			if lines[i] != e.Message {
				t.Fatalf("%s: the terminal and the console differ", stream)
			}
		}
		if span := events[len(events)-1].Timestamp - events[0].Timestamp; span >= (24 * time.Hour).Milliseconds() {
			t.Fatalf("%s: one batch spans %d ms", stream, span)
		}
	}
}

// The 64-bit edition has one trail: the event history of its Simulator.
func TestNativeHistoryHoldsTheOnlyTrail(t *testing.T) {
	var logs memoryLogs
	l := logs.log(t)
	l.Region, l.Token = ARM64Region, "operator"
	var supplied struct {
		Synthetic bool
		Region    string
		Events    []map[string]any
	}
	lookup := ""
	wire := l.Client.Transport
	l.Client = &http.Client{Transport: roundTrip(func(r *http.Request) (*http.Response, error) {
		reply := ""
		switch {
		case r.URL.Path == "/_simulator/v1/cloudtrail/events":
			if json.NewDecoder(r.Body).Decode(&supplied) != nil || r.Header.Get("X-Simulator-Token") != "operator" {
				t.Error("the starting events need the operator")
			}
			reply = `{"synthetic":true,"eventIds":["1","2","3","4","5"]}`
		case r.Header.Get("X-Amz-Target") == LookupTarget:
			body, _ := io.ReadAll(r.Body)
			if r.Header.Get("X-Simulator-Service") != "cloudtrail" || r.Header.Get("X-Simulator-Region") != ARM64Region ||
				!strings.Contains(string(body), `"AttributeKey":"ReadOnly","AttributeValue":"false"`) {
				t.Errorf("unexpected lookup: %s", body)
			}
			reply = lookup
		default:
			return wire.RoundTrip(r)
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(reply))}, nil
	})}
	if err := l.Initialize(Seed{incidentKey, routineKey, "revision-1"}); err != nil {
		t.Fatal(err)
	}
	if !supplied.Synthetic || supplied.Region != ARM64Region || len(supplied.Events) != 5 {
		t.Fatalf("unexpected starting events: %+v", supplied)
	}
	if e := supplied.Events[2]; e["accessKeyId"] != incidentKey || e["sourceIPAddress"] != unknownAddress ||
		e["principalArn"] != "arn:aws:iam::000000000000:user/tc-keep-it-cold-operations" ||
		e["responseElements"].(map[string]any)["revisionId"] != "revision-1" {
		t.Fatalf("unexpected incident event: %v", e)
	}
	if err := l.Record(Change{Action: "protect-storage"}); err != nil {
		t.Fatal(err)
	}
	if _, second := logs.streams[trail]; second || len(logs.streams[changes]) != 5 {
		t.Fatal("the logs hold a second trail or miss the change")
	}
	if _, err := l.Read("log-trail"); err == nil {
		t.Fatal("this edition has no trail stream")
	}
	const event = `{"EventId":"1","EventName":"UpdateAccessKey","EventTime":1766500000,"Resources":[],"CloudTrailEvent":"{}"}`
	lookup = `{"Events":[` + event + `],"NextToken":"private-cursor"}`
	if data, err := l.Read("trail-events"); err != nil || !strings.Contains(string(data), olderEvents) || strings.Contains(string(data), "private-cursor") {
		t.Fatalf("%s %v", data, err)
	}
	for _, lookup = range []string{`{}`, `{"Events":[{"EventId":"1","EventName":"x","CloudTrailEvent":"{"}]}`} {
		if _, err := l.Read("trail-events"); err == nil {
			t.Fatalf("%s must not look like a history", lookup)
		}
	}
}

func TestTrailGainsOnlyDefensiveChanges(t *testing.T) {
	var store memoryLogs
	l := store.log(t)
	if err := l.Initialize(Seed{incidentKey, routineKey, "revision-1"}); err != nil {
		t.Fatal(err)
	}
	start := len(store.streams[trail])
	for _, change := range []Change{
		{Action: "cool"},
		{Action: "s3-settings-saved", Block: exposedBlock},
		{Action: "protect-storage"},
		{Action: "key-status-saved", KeyID: routineKey, Status: "Inactive"},
		{Action: "replace-source", Revision: "revision-2"},
		{Action: "reopen"},
	} {
		if err := l.Record(change); err != nil {
			t.Fatal(change.Action, err)
		}
	}
	if l.Record(Change{Action: "read-object"}) == nil || len(store.streams[trail]) != start+6 {
		t.Fatal("an unknown action must not reach the trail")
	}
	saved := records(t, store.streams[trail])[start:]
	for _, r := range saved {
		if r.UserIdentity != session(respondRole, respondSession) || r.SourceIPAddress != playerAddress {
			t.Fatalf("unexpected player identity: %+v", r.UserIdentity)
		}
	}
	if saved[0].RequestParameters["value"] != "HIDDEN_DUE_TO_SECURITY_REASONS" {
		t.Fatal("the trail must not carry the parameter value")
	}
	if block := saved[1].RequestParameters["PublicAccessBlockConfiguration"].(map[string]any); block["BlockPublicAcls"] != false {
		t.Fatal("a partial save must not look like a full block")
	}
	if p := saved[3].RequestParameters; p["accessKeyId"] != routineKey || p["status"] != "Inactive" {
		t.Fatalf("the trail must name the key that changed: %v", p)
	}
	if saved[4].ResponseElements["revisionId"] != "revision-2" {
		t.Fatal("the trail must name the deployed revision")
	}
}

func TestTrailReadIsCompleteOrFails(t *testing.T) {
	var store memoryLogs
	l := store.log(t)
	if err := l.Initialize(Seed{incidentKey, routineKey, "revision-1"}); err != nil {
		t.Fatal(err)
	}
	read := func() (page struct {
		Events    []lookupEvent
		NextToken string
	}, err error) {
		data, err := l.Read("trail-events")
		if err == nil {
			err = json.Unmarshal(data, &page)
		}
		return page, err
	}
	page, err := read()
	if err != nil || len(page.Events) != 5 || page.NextToken != "" {
		t.Fatalf("%d events, %v", len(page.Events), err)
	}
	newest, oldest := page.Events[0], page.Events[4]
	if newest.Time < oldest.Time || newest.Username != "tc-keep-it-cold-operations" || newest.KeyID != routineKey {
		t.Fatalf("unexpected newest event: %+v", newest)
	}
	if oldest.Username != "kitchen-release" || oldest.Resources[0] != (lookupResource{"AWS::Lambda::Function", functionName}) {
		t.Fatalf("unexpected oldest event: %+v", oldest)
	}
	for range maxRecords {
		if err := l.Record(Change{Action: "s3-settings-saved", Block: exposedBlock}); err != nil {
			t.Fatal(err)
		}
	}
	if page, err = read(); err != nil || len(page.Events) != maxRecords || page.NextToken == "" {
		t.Fatal("a cut-off history must say that older events exist")
	}
	// The evidence copy holds the trail and both full logs in one 128 KiB reply.
	if data, err := l.Read("trail-events"); err != nil || len(data) > 80<<10 {
		t.Fatalf("a full page takes %d bytes: %v", len(data), err)
	}
	store.streams[trail] = append(store.streams[trail], logEvent{Message: "not a record"})
	if _, err = read(); err == nil {
		t.Fatal("an unreadable record must fail the whole read")
	}
	store.broken = true
	if _, err = read(); err == nil {
		t.Fatal("an unavailable log must not look empty")
	}
}
