package exerciselogs

import (
	"crypto/rand"
	"encoding/json"
	"fmt"
	"time"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

// The exercise trail holds synthetic management events in the CloudTrail record
// shape. It starts from fixed events and then gains only the player's own
// defensive changes. Object reads are data events and are never recorded, so
// their absence here says nothing about whether an object was read.
//
// The 32-bit edition keeps this trail in a log stream. In the 64-bit edition
// the Simulator's event history holds it: supply adds the fixed events, and the
// Simulator itself records what the player changes.
const (
	trail          = "cloudtrail-events.log"
	functionName   = "keep-it-cold-controller"
	bucketName     = "tc-keep-it-cold-defense-browser-retained"
	setpointName   = "/tc-keep-it-cold-defense-browser/setpoint"
	modeName       = "/tc-keep-it-cold-defense-browser/operations-mode"
	deployRole     = "tc-keep-it-cold-deploy"
	deploySession  = "kitchen-release"
	respondRole    = "tc-keep-it-cold-responder"
	respondSession = "practice-session"
	// RFC 5737 documentation addresses. None of them belongs to a real host.
	officeAddress  = "198.51.100.24"
	unknownAddress = "203.0.113.77"
	playerAddress  = "192.0.2.10"
)

// Seed carries identifiers the fixture has just created. None of them signs a request.
type Seed struct {
	IncidentKey string
	RoutineKey  string
	Revision    string
}

type identity struct {
	Type        string `json:"type"`
	UserName    string `json:"userName,omitempty"`
	AccessKeyID string `json:"accessKeyId,omitempty"`
	ARN         string `json:"arn"`
}

type record struct {
	EventTime         string         `json:"eventTime"`
	EventName         string         `json:"eventName"`
	EventSource       string         `json:"eventSource"`
	UserIdentity      identity       `json:"userIdentity"`
	SourceIPAddress   string         `json:"sourceIPAddress"`
	RequestParameters map[string]any `json:"requestParameters"`
	ResponseElements  map[string]any `json:"responseElements"`
	AWSRegion         string         `json:"awsRegion"`
	ReadOnly          bool           `json:"readOnly"`
	ManagementEvent   bool           `json:"managementEvent"`
	EventCategory     string         `json:"eventCategory"`
	EventType         string         `json:"eventType"`
	EventVersion      string         `json:"eventVersion"`
	EventID           string         `json:"eventID"`
}

func operationsUser(key string) identity {
	return identity{
		Type: "IAMUser", UserName: incidentevidence.Owner, AccessKeyID: key,
		ARN: "arn:aws:iam::000000000000:user/" + incidentevidence.Owner,
	}
}

func session(role, name string) identity {
	return identity{Type: "AssumedRole", ARN: "arn:aws:sts::000000000000:assumed-role/" + role + "/" + name}
}

func functionUpdate(revision string) record {
	r := record{
		EventName: "UpdateFunctionCode20150331v2", EventSource: "lambda.amazonaws.com",
		RequestParameters: map[string]any{"functionName": functionName},
	}
	if revision != "" {
		r.ResponseElements = map[string]any{"functionName": functionName, "revisionId": revision}
	}
	return r
}

// Like CloudTrail, name the parameter but never its value.
func parameterUpdate(name string) record {
	return record{
		EventName: "PutParameter", EventSource: "ssm.amazonaws.com",
		RequestParameters: map[string]any{
			"name": name, "type": "String", "overwrite": true, "value": "HIDDEN_DUE_TO_SECURITY_REASONS",
		},
	}
}

func blockUpdate(block map[string]bool) record {
	return record{
		EventName: "PutBucketPublicAccessBlock", EventSource: "s3.amazonaws.com",
		RequestParameters: map[string]any{"bucketName": bucketName, "PublicAccessBlockConfiguration": block},
	}
}

func (r record) by(who identity, address string, at time.Time) record {
	r.UserIdentity, r.SourceIPAddress = who, address
	r.EventTime = at.UTC().Format(time.RFC3339)
	return r
}

// The settings the fixture gives the bucket. The recorded change must match them.
var exposedBlock = map[string]bool{
	"BlockPublicAcls": false, "IgnorePublicAcls": true, "BlockPublicPolicy": true, "RestrictPublicBuckets": true,
}

var fullBlock = map[string]bool{
	"BlockPublicAcls": true, "IgnorePublicAcls": true, "BlockPublicPolicy": true, "RestrictPublicBuckets": true,
}

// startingEvents tells one incident among ordinary work: a normal deployment of
// the same function, and a routine change by the same user with the other key.
// One PutLogEvents batch may not span more than 24 hours.
func startingEvents(seed Seed, now time.Time) []record {
	release := session(deployRole, deploySession)
	before := func(d time.Duration) time.Time { return now.Add(-d) }
	return []record{
		functionUpdate("").by(release, officeAddress, before(21*time.Hour)),
		blockUpdate(exposedBlock).by(release, officeAddress, before(47*time.Minute)),
		functionUpdate(seed.Revision).by(operationsUser(seed.IncidentKey), unknownAddress, before(replacedBefore)),
		parameterUpdate(setpointName).by(operationsUser(seed.IncidentKey), unknownAddress, before(heatedBefore)),
		parameterUpdate(modeName).by(operationsUser(seed.RoutineKey), officeAddress, before(maintenanceBefore)),
	}
}

func (c Change) event(now time.Time) (record, bool) {
	var r record
	switch c.Action {
	case "cool":
		r = parameterUpdate(setpointName)
	case "reopen":
		r = parameterUpdate(modeName)
	case "protect-storage":
		r = blockUpdate(fullBlock)
	case "s3-settings-saved":
		r = blockUpdate(c.Block)
	case "key-status-saved":
		r = record{
			EventName: "UpdateAccessKey", EventSource: "iam.amazonaws.com",
			RequestParameters: map[string]any{"userName": incidentevidence.Owner, "accessKeyId": c.KeyID, "status": c.Status},
		}
	case "replace-source":
		r = functionUpdate(c.Revision)
	default:
		return record{}, false
	}
	return r.by(session(respondRole, respondSession), playerAddress, now), true
}

func (l Log) writeTrail(start bool, records ...record) error {
	entries := make([]entry, 0, len(records))
	for _, r := range records {
		at, err := time.Parse(time.RFC3339, r.EventTime)
		if err != nil {
			return errLogs
		}
		r.AWSRegion, r.EventCategory, r.EventType, r.EventVersion = l.region(), "Management", "AwsApiCall", "1.11"
		r.ManagementEvent = true
		r.EventID = eventID()
		line, err := json.Marshal(r)
		if err != nil {
			return errLogs
		}
		entries = append(entries, entry{at, string(line)})
	}
	return l.write(trail, start, entries...)
}

// supply hands the starting events to the Simulator's operator-only control,
// which marks each one as synthetic. AWS has no such call, and no participant
// session can make it.
func (l Log) supply(records []record) error {
	type event struct {
		Time       string           `json:"eventTime"`
		Source     string           `json:"eventSource"`
		Name       string           `json:"eventName"`
		Principal  string           `json:"principalArn"`
		KeyID      string           `json:"accessKeyId,omitempty"`
		Address    string           `json:"sourceIPAddress"`
		Parameters map[string]any   `json:"requestParameters"`
		Response   map[string]any   `json:"responseElements,omitempty"`
		Resources  []lookupResource `json:"resources"`
	}
	events := make([]event, 0, len(records))
	for _, r := range records {
		events = append(events, event{
			r.EventTime, r.EventSource, r.EventName, r.UserIdentity.ARN, r.UserIdentity.AccessKeyID, r.SourceIPAddress,
			r.RequestParameters, r.ResponseElements, r.resources(),
		})
	}
	data, err := l.post("/_simulator/v1/cloudtrail/events", "", "", map[string]any{
		"synthetic": true, "region": l.region(), "events": events,
	})
	var saved struct {
		Synthetic bool     `json:"synthetic"`
		IDs       []string `json:"eventIds"`
	}
	if err != nil || json.Unmarshal(data, &saved) != nil || !saved.Synthetic || len(saved.IDs) != len(events) {
		return errLogs
	}
	return nil
}

func eventID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6], b[8] = b[6]&0x0f|0x40, b[8]&0x3f|0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[:4], b[4:6], b[6:8], b[8:10], b[10:])
}

type lookupResource struct {
	Type string `json:"ResourceType"`
	Name string `json:"ResourceName"`
}

type lookupEvent struct {
	ID        string           `json:"EventId"`
	Name      string           `json:"EventName"`
	ReadOnly  string           `json:"ReadOnly"`
	KeyID     string           `json:"AccessKeyId,omitempty"`
	Time      int64            `json:"EventTime"`
	Source    string           `json:"EventSource"`
	Username  string           `json:"Username"`
	Resources []lookupResource `json:"Resources"`
	Record    string           `json:"CloudTrailEvent"`
}

func (r record) resources() []lookupResource {
	name := func(key string) string {
		value, _ := r.RequestParameters[key].(string)
		return value
	}
	switch r.EventSource {
	case "lambda.amazonaws.com":
		return []lookupResource{{"AWS::Lambda::Function", name("functionName")}}
	case "s3.amazonaws.com":
		return []lookupResource{{"AWS::S3::Bucket", name("bucketName")}}
	case "ssm.amazonaws.com":
		return []lookupResource{{"AWS::SSM::Parameter", name("name")}}
	case "iam.amazonaws.com":
		return []lookupResource{{"AWS::IAM::AccessKey", name("accessKeyId")}, {"AWS::IAM::User", name("userName")}}
	}
	return []lookupResource{}
}

func (r record) username() string {
	if r.UserIdentity.UserName != "" {
		return r.UserIdentity.UserName
	}
	for i := len(r.UserIdentity.ARN) - 1; i >= 0; i-- {
		if r.UserIdentity.ARN[i] == '/' {
			return r.UserIdentity.ARN[i+1:]
		}
	}
	return r.UserIdentity.ARN
}

// LookupTarget is the one CloudTrail operation the exercise uses.
const LookupTarget = "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents"

type lookupPage struct {
	Events    []lookupEvent `json:"Events"`
	NextToken string        `json:"NextToken,omitempty"`
}

// nativeEvents returns the newest changes of the Simulator's own history, in the
// same shape as Events. Reads are left out: the player's own lookups are events
// too, and would soon fill the page.
func (l Log) nativeEvents() ([]byte, error) {
	data, err := l.post("/", "cloudtrail", LookupTarget, map[string]any{
		"LookupAttributes": []map[string]string{{"AttributeKey": "ReadOnly", "AttributeValue": "false"}},
		"MaxResults":       maxRecords,
	})
	var page lookupPage
	if err != nil || json.Unmarshal(data, &page) != nil || page.Events == nil || len(page.Events) > maxRecords {
		return nil, errLogs
	}
	for _, event := range page.Events {
		if event.ID == "" || event.Name == "" || !json.Valid([]byte(event.Record)) {
			return nil, errLogs
		}
	}
	if page.NextToken != "" {
		page.NextToken = olderEvents
	}
	return json.Marshal(page)
}

// olderEvents says that older records exist. It is not a cursor: the fixed
// reads never return those records.
const olderEvents = "older-events"

// Events returns the stored trail in the LookupEvents response shape, newest
// first. One unreadable record fails the whole read: a shorter history must
// never look like a complete one.
func (l Log) Events() ([]byte, error) {
	lines, err := l.lines(trail)
	if err != nil {
		return nil, err
	}
	result := lookupPage{Events: make([]lookupEvent, 0, len(lines))}
	for i := len(lines) - 1; i >= 0; i-- {
		var r record
		if json.Unmarshal([]byte(lines[i].Message), &r) != nil || r.EventID == "" || r.EventName == "" {
			return nil, errLogs
		}
		at, err := time.Parse(time.RFC3339, r.EventTime)
		if err != nil {
			return nil, errLogs
		}
		result.Events = append(result.Events, lookupEvent{
			ID: r.EventID, Name: r.EventName, ReadOnly: fmt.Sprint(r.ReadOnly), KeyID: r.UserIdentity.AccessKeyID,
			Time: at.Unix(), Source: r.EventSource, Username: r.username(), Resources: r.resources(), Record: lines[i].Message,
		})
	}
	if len(lines) == maxRecords {
		result.NextToken = olderEvents
	}
	data, err := json.Marshal(result)
	if err != nil || len(data) > maxResponse {
		return nil, errLogs
	}
	return data, nil
}
