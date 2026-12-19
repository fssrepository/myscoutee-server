package util

import (
	"golang.org/x/text/unicode/norm"
	"strings"
	"unicode"
)

func NormalizeTopic(v string) string {
	text := strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(v), "#"))
	return strings.Map(func(r rune) rune {
		if unicode.Is(unicode.M, r) {
			return -1
		}
		return r
	}, norm.NFD.String(strings.ToLower(text)))
}
