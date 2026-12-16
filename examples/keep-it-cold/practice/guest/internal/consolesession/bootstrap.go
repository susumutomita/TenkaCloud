package consolesession

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strings"
)

// openPractice uses the existing host-only issuance API. Login itself always
// uses the newly issued participant token and the normal native session route.
func (s *Session) openPractice(ctx context.Context, credential func() (string, error)) error {
	if s.Active(ctx) {
		return nil
	}
	operatorToken, err := credential()
	if err != nil || !localToken.MatchString(operatorToken) {
		return errSignIn
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, origin+issue,
		strings.NewReader(`{"Principal":"`+practicePrincipal+`"}`))
	if err != nil {
		return errSignIn
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("X-Simulator-Token", operatorToken)
	// This control request must not read or modify the participant's cookie jar.
	issuer := *s.client
	issuer.Jar = nil
	response, err := issuer.Do(request)
	if err != nil {
		return errSignIn
	}
	defer response.Body.Close()
	const maxIssued = 4096
	body, err := io.ReadAll(io.LimitReader(response.Body, maxIssued+1))
	var payload struct {
		AccessToken string
		Principal   string
	}
	if err != nil || len(body) > maxIssued || response.StatusCode != http.StatusOK ||
		json.Unmarshal(body, &payload) != nil || payload.Principal != practicePrincipal ||
		!localToken.MatchString(payload.AccessToken) || payload.AccessToken == operatorToken {
		return errSignIn
	}
	return s.SignIn(ctx, practicePrincipal, payload.AccessToken)
}
