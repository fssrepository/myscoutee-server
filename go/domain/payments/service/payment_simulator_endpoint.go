package service

import (
	"net/url"
	"slices"
	"strings"
)

func simulatorEndpoint(base string) string {
	u, err := url.Parse(strings.TrimSpace(base))
	if err != nil || !slices.Contains([]string{"localhost", "127.0.0.1", "::1", "payment-simulator"}, strings.ToLower(u.Hostname())) || u.User != nil || u.RawQuery != "" || u.ForceQuery || u.Fragment != "" || (u.Scheme != "http" && u.Scheme != "https") {
		return ""
	}
	return strings.TrimRight(u.String(), "/")
}
