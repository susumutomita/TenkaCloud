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
		"\nThis copy of the key ID was left in the bucket by mistake.\n" +
		"このキーIDの控えは、誤ってこのバケットに残されたものです。\n" +
		"Exercise ID only. It cannot be used to sign in.\n" +
		"演習用のIDで、認証には使えません。\n" +
		"This record contains no signing credential.\n"
}
