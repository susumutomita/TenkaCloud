package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"net/http"
	"os"
	"time"
)

// Both processes agree on numbered files in the private VM. No shell interpreter is involved.
func serveMailbox(rootPath string, client *http.Client, token func() (string, error)) error {
	root, err := os.OpenRoot(rootPath)
	if err != nil {
		return err
	}
	defer root.Close()
	for id := 1; id <= 256; id++ {
		name := fmt.Sprintf("console-request-%d.json", id)
		expiry := time.Now().Add(20 * time.Minute)
		for {
			if time.Now().After(expiry) {
				return errors.New("practice mailbox expired")
			}
			info, err := root.Lstat(name)
			if errors.Is(err, fs.ErrNotExist) {
				time.Sleep(120 * time.Millisecond)
				continue
			}
			if err != nil || !info.Mode().IsRegular() {
				return errors.New("invalid practice mailbox entry")
			}
			if err := answerFile(root, name, id, client, token); err != nil {
				return err
			}
			break
		}
	}
	return nil
}

func answerFile(root *os.Root, name string, id int, client *http.Client, token func() (string, error)) error {
	in, err := root.Open(name)
	if err != nil {
		return err
	}
	val := replyFor(in, client, token)
	if err := in.Close(); err != nil {
		return err
	}
	tmp := fmt.Sprintf(".console-part-%d", id)
	out, err := root.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	err = errors.Join(json.NewEncoder(out).Encode(val), out.Close())
	if err != nil {
		return err
	}
	if err := root.Remove(name); err != nil {
		return err
	}
	return root.Rename(tmp, fmt.Sprintf("console-reply-%d.json", id))
}
