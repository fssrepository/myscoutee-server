package api

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	paths "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	"net/url"
	"slices"
	"strings"
)

type DocumentAttachment struct {
	Name      string  `json:"name" bson:"name"`
	URL       string  `json:"url" bson:"url"`
	MimeType  *string `json:"mimeType" bson:"mimeType"`
	SizeBytes int64   `json:"sizeBytes" bson:"sizeBytes"`
}

func (f DocumentAttachment) Valid(owners []string, existing []DocumentAttachment) bool {
	if strings.TrimSpace(f.Name) == "" || util.Length(f.Name) > 250 || f.URL == "" || f.MimeType == nil || f.SizeBytes <= 0 || f.SizeBytes > 10485760 {
		return false
	}
	for _, old := range existing {
		if old.Name == f.Name && old.URL == f.URL && old.MimeType != nil && *old.MimeType == *f.MimeType && old.SizeBytes == f.SizeBytes {
			return true
		}
	}
	encoded, ok := strings.CutPrefix(f.URL, "/api/media/private?key=")
	if !ok {
		return false
	}
	key, err := url.QueryUnescape(encoded)
	if err != nil || !paths.ValidKey(key) {
		return false
	}
	parts := strings.Split(key, "/")
	return len(parts) == 5 && parts[0] == "private" && parts[1] == "documents" && slices.ContainsFunc(owners, func(id string) bool { return parts[2] == paths.StorageSegment(id) })
}
