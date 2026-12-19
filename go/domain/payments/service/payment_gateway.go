package service

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strings"
)

type authorizationResult struct {
	Provider, CheckoutID, AuthorizationID, Status         string
	Amount                                                float64
	Currency, ActionURL, CaptureBeforeISO, ProviderStatus string
}
type refundResult struct {
	Provider, AuthorizationID, RefundID, Status string
	Amount                                      float64
	Currency, ProviderStatus                    string
}

func (g paymentGateway) request(ctx context.Context, method, path, body string, headers map[string]string, result any) int {
	req, err := http.NewRequestWithContext(ctx, method, g.endpoint+path, strings.NewReader(body))
	if err != nil {
		return 503
	}
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	resp, err := gatewayHTTP.Do(req)
	if err != nil {
		return 502
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return 502
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 1024*1024+1))
	if err != nil || len(raw) > 1024*1024 || json.Unmarshal(raw, result) != nil {
		return 502
	}
	return 200
}
