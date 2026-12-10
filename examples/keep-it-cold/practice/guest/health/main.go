package main

import (
	"fmt"
	"net"
	"net/http"
	"os"
	"strings"
	"time"
)

func main() {
	t, err := os.ReadFile("/tmp/keep-token")
	if err != nil {
		fmt.Println("guest health: token file not available")
		os.Exit(1)
	}
	client := &http.Client{Timeout: 3 * time.Second, Transport: &http.Transport{DialContext: (&net.Dialer{Timeout: time.Second}).DialContext}, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	for _, mode := range []bool{false, true} {
		req, _ := http.NewRequest("GET", "http://127.0.0.1:4566/_simulator/health", nil)
		if mode {
			req.Header.Set("X-Simulator-Token", strings.TrimSpace(string(t)))
		}
		res, err := client.Do(req)
		if err != nil {
			fmt.Println("guest health: request not ready")
			os.Exit(2)
		}
		res.Body.Close()
		fmt.Printf("guest health authenticated=%t status=%d\n", mode, res.StatusCode)
		if (mode && res.StatusCode != 200) || (!mode && res.StatusCode != 401) {
			os.Exit(3)
		}
	}
}
