package config

import (
	"cmp"
	"os"
	"strconv"
	"strings"
	"time"
)

type Registry struct {
	Demo, Enabled, OutboundAllowed, Confirmed, TrustOnFirstUse, AllowHTTP bool
	BaseURL, Scope, PrivateKey, PublicKey, StateDir, PackageKey           string
	ExpectedFingerprint, SoftwareVersion, HTTPHosts                       string
	ConnectTimeout, RequestTimeout, RetryDelay                            time.Duration
	MaxResponseBytes                                                      int
}

func Load(demo bool) Registry {
	prefix, keys, state := "REGISTRY_", "/etc/myscoutee/registry/", "/var/lib/myscoutee/registry"
	if demo {
		prefix, keys, state = "REGISTRY_DEMO_", "/var/lib/myscoutee/registry-demo/keys/", "/var/lib/myscoutee/registry-demo/state"
	}
	env := func(k string) string { return strings.TrimSpace(os.Getenv(k)) }
	on := func(k string) bool { return strings.EqualFold(env(k), "true") }
	duration := func(k string, fallback time.Duration) time.Duration {
		s := env("REGISTRY_" + k)
		if _, err := strconv.ParseUint(s, 10, 64); err == nil {
			s += "ms"
		}
		if d, err := time.ParseDuration(s); err == nil && d > 0 {
			return d
		}
		return fallback
	}
	limit, err := strconv.Atoi(env("REGISTRY_MAX_RESPONSE_BYTES"))
	if err != nil {
		limit = 1048576
	}
	return Registry{
		Demo: demo, Enabled: on("REGISTRY_ENABLED"), OutboundAllowed: demo || on("REGISTRY_OUTBOUND_ALLOWED"),
		Confirmed: !demo && on("REGISTRY_OPERATOR_REGISTRATION_CONFIRMED"), TrustOnFirstUse: !demo && on("REGISTRY_TRUST_ON_FIRST_USE"),
		BaseURL: env(prefix + "BASE_URL"), Scope: env(prefix + "SCOPE"),
		PrivateKey:          cmp.Or(env(prefix+"PRIVATE_KEY_PATH"), keys+"deployment-private-key.pem"),
		PublicKey:           cmp.Or(env(prefix+"PUBLIC_KEY_PATH"), keys+"deployment-public-key.der"),
		StateDir:            cmp.Or(env(prefix+"STATE_DIR"), state),
		PackageKey:          cmp.Or(env("OPERATOR_UPDATE_RELEASE_PUBLIC_KEY_PATH"), "/etc/myscoutee/update/release-public-key.pem"),
		ExpectedFingerprint: env(prefix + "EXPECTED_KEY_FINGERPRINT"), SoftwareVersion: cmp.Or(env("MYSCOUTEE_VERSION"), "unknown"),
		AllowHTTP: on(prefix + "ALLOW_INSECURE_HTTP"), HTTPHosts: env(prefix + "INSECURE_HTTP_ALLOWED_HOSTS"),
		ConnectTimeout: duration("CONNECT_TIMEOUT", 5*time.Second), RequestTimeout: duration("REQUEST_TIMEOUT", 20*time.Second),
		RetryDelay: duration("RETRY_DELAY", time.Minute), MaxResponseBytes: min(4194304, max(1024, limit)),
	}
}
