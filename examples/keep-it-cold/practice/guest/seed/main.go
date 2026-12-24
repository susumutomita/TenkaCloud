package main

import (
	"archive/zip"
	"bytes"
	_ "embed"
	"encoding/json"
	"encoding/xml"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"

	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/consolesession"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/exerciselogs"
	"github.com/susumutomita/TenkaCloud/examples/keep-it-cold/practice/guest/internal/incidentevidence"
)

//go:embed controller.py
var starter []byte

// incidentTemplate holds the settings that the incident has left behind: a
// bucket that is not fully blocked, the wrong temperature and the wrong mode.
func incidentTemplate(bucket, setpoint, mode string) string {
	return fmt.Sprintf(`{"Resources":{
"Storage":{"Type":"AWS::S3::Bucket","Properties":{"BucketName":%q,"PublicAccessBlockConfiguration":{"BlockPublicAcls":false,"IgnorePublicAcls":true,"BlockPublicPolicy":true,"RestrictPublicBuckets":true}}},
"Setpoint":{"Type":"AWS::SSM::Parameter","Properties":{"Name":%q,"Type":"String","Value":"70"}},
"Mode":{"Type":"AWS::SSM::Parameter","Properties":{"Name":%q,"Type":"String","Value":"maintenance"}}}}`, bucket, setpoint, mode)
}

func main() {
	tokenFile := os.Getenv("TENKA_FRIDGE_TOKEN_FILE")
	if tokenFile == "" {
		tokenFile = "/tmp/keep-token"
	}
	raw, err := os.ReadFile(tokenFile)
	if err != nil {
		os.Exit(1)
	}
	c := &http.Client{Timeout: 70 * time.Second, Transport: &http.Transport{DialContext: (&net.Dialer{Timeout: time.Second}).DialContext}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	send := func(method, path, target string, body any, want int) {
		input, e := json.Marshal(body)
		if e != nil {
			os.Exit(2)
		}
		req, _ := http.NewRequest(method, "http://127.0.0.1:4566"+path, bytes.NewReader(input))
		req.Header.Set("X-Simulator-Token", strings.TrimSpace(string(raw)))
		req.Header.Set("X-Simulator-Service", "lambda")
		req.Header.Set("Content-Type", "application/json")
		if target != "" {
			req.Header.Set("X-Amz-Target", target)
			req.Header.Set("Content-Type", "application/x-amz-json-1.1")
			req.Header.Del("X-Simulator-Service")
		}
		resp, e := c.Do(req)
		if e != nil {
			fmt.Fprintln(os.Stderr, "Training simulator did not respond")
			os.Exit(2)
		}
		_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 16384))
		resp.Body.Close()
		if resp.StatusCode != want {
			fmt.Fprintf(os.Stderr, "Training simulator returned HTTP %d (%s %s)\n", resp.StatusCode, method, path)
			os.Exit(3)
		}
	}
	const bucket = "/tc-keep-it-cold-defense-browser-retained"
	token := strings.TrimSpace(string(raw))
	wire := func(service, method, path, ctype, body string, want int) []byte {
		req, e := http.NewRequest(method, "http://127.0.0.1:4566"+path, strings.NewReader(body))
		if e != nil {
			os.Exit(8)
		}
		req.Header.Set("X-Simulator-Token", token)
		req.Header.Set("X-Simulator-Service", service)
		req.Header.Set("Content-Type", ctype)
		res, e := c.Do(req)
		if e != nil {
			fmt.Println("演習用Simulatorに接続できません。")
			os.Exit(8)
		}
		defer res.Body.Close()
		if res.StatusCode != want {
			fmt.Printf("演習用Simulator: HTTP %d (%s)\n", res.StatusCode, service)
			os.Exit(8)
		}
		data, err := io.ReadAll(io.LimitReader(res.Body, 65537))
		if err != nil || len(data) > 65536 {
			os.Exit(8)
		}
		return data
	}
	iam := func(action string, values url.Values) []byte {
		values.Set("Action", action)
		values.Set("Version", "2010-05-08")
		return wire("iam", "POST", "/", "application/x-www-form-urlencoded", values.Encode(), 200)
	}
	const setpoint = "/tc-keep-it-cold-defense-browser/setpoint"
	const mode = "/tc-keep-it-cold-defense-browser/operations-mode"
	put := func(name, value string) {
		send("POST", "/", "AmazonSSM.PutParameter", map[string]any{"Name": name, "Type": "String", "Value": value, "Overwrite": true}, 200)
	}
	arm64 := os.Getenv("TENKA_FRIDGE_ARM64_PARTICIPANT") == "1"
	logs := exerciselogs.Log{Client: c, Token: token, ReadableGuestLogs: os.Getenv("TENKA_FRIDGE_READABLE_LOGS") == "1"}
	if arm64 {
		logs.Region = exerciselogs.ARM64Region
	}
	if len(os.Args) == 2 {
		// Only the successful actions return normally; unsupported or failed requests exit.
		defer func() {
			if err := logs.Record(exerciselogs.Change{Action: os.Args[1]}); err != nil {
				fmt.Fprintln(os.Stderr, "Exercise change saved; log delivery failed.")
			}
		}()
		if os.Args[1] == "protect-storage" {
			wire("s3", "PUT", bucket+"?publicAccessBlock", "application/xml", `<PublicAccessBlockConfiguration><BlockPublicAcls>true</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>`, 200)
			fmt.Println("演習バケットのパブリックアクセスをブロックしました。")
			return
		}
		if os.Args[1] == "cool" {
			put(setpoint, "4")
			fmt.Println("設定温度: 4℃")
			return
		}
		if os.Args[1] == "reopen" {
			put(mode, "kitchen-service")
			fmt.Println("運用モード: 営業")
			return
		}
		fmt.Fprintln(os.Stderr, "Unsupported training action")
		os.Exit(7)
	}
	// Native IAM metadata in an isolated guest. Persist only the incident ID,
	// not the dummy signing material returned by the simulator.
	iam("CreateUser", url.Values{"UserName": {incidentevidence.Owner}})
	createKey := func() string {
		var c struct {
			XMLName xml.Name `xml:"CreateAccessKeyResponse"`
			ID      string   `xml:"CreateAccessKeyResult>AccessKey>AccessKeyId"`
		}
		b := iam("CreateAccessKey", url.Values{"UserName": {incidentevidence.Owner}})
		if xml.Unmarshal(b, &c) != nil || !incidentevidence.ValidID.MatchString(c.ID) {
			fmt.Fprintln(os.Stderr, "Simulator did not return an inert IAM access key ID.")
			os.Exit(8)
		}
		return c.ID
	}
	incidentID := createKey()
	routineID := createKey() // A second key must not satisfy incident recovery.
	if err := os.WriteFile(incidentevidence.RecordPath, []byte(incidentID), 0o600); err != nil {
		os.Exit(8)
	}
	// Require a native configuration change even on complete-by-default S3.
	// Public policies are absent; public ACLs are ignored
	// and public bucket policies remain blocked and restricted.
	const report = bucket + "/incident-report.txt"
	if arm64 {
		// The Simulator records a saved S3 setting and a saved parameter in the
		// event history the player investigates, but not what a stack creates.
		// The setup must not look like part of the incident.
		wire("cloudformation", "POST", "/", "application/x-www-form-urlencoded", url.Values{
			"Action": {"CreateStack"}, "Version": {"2010-05-15"}, "StackName": {"kitchen"}, "TemplateBody": {incidentTemplate(bucket[1:], setpoint, mode)},
		}.Encode(), 200)
		var block struct {
			XMLName xml.Name `xml:"PublicAccessBlockConfiguration"`
			ACLs    string   `xml:"BlockPublicAcls"`
			Policy  string   `xml:"BlockPublicPolicy"`
		}
		saved := wire("s3", "GET", bucket+"?publicAccessBlock", "application/xml", "", 200)
		if xml.Unmarshal(saved, &block) != nil || block.ACLs != "false" || block.Policy != "true" {
			fmt.Fprintln(os.Stderr, "Simulator did not create the exercise bucket.")
			os.Exit(8)
		}
		// A missing parameter answers with an error status, which ends the setup.
		send("POST", "/", "AmazonSSM.GetParameter", map[string]any{"Name": setpoint}, 200)
		send("POST", "/", "AmazonSSM.GetParameter", map[string]any{"Name": mode}, 200)
		wire("s3", "PUT", report, "text/plain", incidentevidence.Report(incidentID), 200)
	} else {
		wire("s3", "PUT", bucket, "application/xml", "", 200)
		wire("s3", "PUT", report, "text/plain", incidentevidence.Report(incidentID), 200)
		wire("s3", "PUT", bucket+"?publicAccessBlock", "application/xml", `<PublicAccessBlockConfiguration><BlockPublicAcls>false</BlockPublicAcls><IgnorePublicAcls>true</IgnorePublicAcls><BlockPublicPolicy>true</BlockPublicPolicy><RestrictPublicBuckets>true</RestrictPublicBuckets></PublicAccessBlockConfiguration>`, 200)
		put(setpoint, "70")
		put(mode, "maintenance")
	}
	policy := map[string]any{"Version": "2012-10-17", "Statement": []any{map[string]any{"Effect": "Allow", "Action": "ssm:GetParameter", "Resource": []string{"arn:aws:ssm:us-east-1:000000000000:parameter" + setpoint, "arn:aws:ssm:us-east-1:000000000000:parameter" + mode}}}}
	const roleName = "executor"
	const expectedRole = "arn:aws:iam::000000000000:role/" + roleName
	const trust = `{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}`
	iam("CreateRole", url.Values{"RoleName": {roleName}, "AssumeRolePolicyDocument": {trust}})
	var nativeRole struct {
		XMLName xml.Name `xml:"GetRoleResponse"`
		ARN     string   `xml:"GetRoleResult>Role>Arn"`
	}
	if xml.Unmarshal(iam("GetRole", url.Values{"RoleName": {roleName}}), &nativeRole) != nil || nativeRole.ARN != expectedRole {
		fmt.Fprintln(os.Stderr, "Simulator did not create the Lambda execution role.")
		os.Exit(8)
	}
	document, err := json.Marshal(policy)
	if err != nil {
		os.Exit(8)
	}
	iam("PutRolePolicy", url.Values{"RoleName": {roleName}, "PolicyName": {"ReadFridgeSettings"}, "PolicyDocument": {string(document)}})
	var payload bytes.Buffer
	z := zip.NewWriter(&payload)
	f, err := z.Create("index.py")
	if err != nil {
		os.Exit(4)
	}
	if _, err = f.Write(starter); err != nil {
		os.Exit(4)
	}
	if err = z.Close(); err != nil {
		os.Exit(4)
	}
	send("POST", "/2015-03-31/functions", "", map[string]any{"FunctionName": "keep-it-cold-controller", "Runtime": "python3.12", "Handler": "index.handler", "Role": nativeRole.ARN, "Timeout": 30, "Environment": map[string]any{"Variables": map[string]string{"SETPOINT_PARAMETER": setpoint, "MODE_PARAMETER": mode}}, "Code": map[string]any{"ZipFile": payload.Bytes()}}, 201)
	var savedFunction struct {
		Role     string `json:"Role"`
		Revision string `json:"RevisionId"`
	}
	config := wire("lambda", "GET", "/2015-03-31/functions/keep-it-cold-controller/configuration", "application/json", "", 200)
	if json.Unmarshal(config, &savedFunction) != nil || savedFunction.Role != nativeRole.ARN {
		fmt.Fprintln(os.Stderr, "The saved Lambda does not reference the native IAM execution role.")
		os.Exit(8)
	}
	seed := exerciselogs.Seed{IncidentKey: incidentID, RoutineKey: routineID, Revision: savedFunction.Revision}
	if err := logs.Initialize(seed); err != nil {
		fmt.Fprintln(os.Stderr, "Exercise log initialization failed.")
		os.Exit(9)
	}
	if arm64 {
		if err := consolesession.ProvisionPracticeParticipant(c, token); err != nil {
			fmt.Fprintln(os.Stderr, "Exercise participant console policy initialization failed.")
			os.Exit(9)
		}
	}
	fmt.Println("Training fixtures ready")
}
