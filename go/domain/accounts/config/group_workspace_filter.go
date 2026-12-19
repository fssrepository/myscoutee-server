package config

import "strings"

func AccountPath(path string) bool {
	for _, prefix := range []string{"groups", "notifications", "i18n", "admin", "operator", "privacy", "help", "terms", "explanations", "integrations/v1"} {
		if path == "/"+prefix || strings.HasPrefix(path, "/"+prefix+"/") {
			return true
		}
	}
	switch path {
	case "/auth/me/logout", "/auth/me/delete", "/auth/me/feedback", "/auth/me/partner-invite/claim":
		return true
	}
	return strings.HasPrefix(path, "/auth/") && path != "/auth/me" && !strings.HasPrefix(path, "/auth/me/")
}
