// Package incidentevidence carries key identity only. It never stores signing material.
package incidentevidence

import "regexp"

const (
	Owner      = "tc-keep-it-cold-operations"
	RecordPath = "/tmp/keep-it-cold-incident-key-id"
)

var ValidID = regexp.MustCompile(`^SIMK[A-F0-9]{16}$`)

func Report(id string) string {
	return "Incident record / インシデント調査記録\nIAM user: " + Owner +
		"\nAccess key ID: " + id +
		"\nReview S3 access and deactivate the matching key in IAM.\n" +
		"This record contains no signing credential.\n"
}
