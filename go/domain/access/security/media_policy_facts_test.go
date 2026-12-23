package security

import (
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"

	policy "github.com/fssrepository/myscoutee-base/server/go/domain/access/security/media"
)

func TestWorkspaceProfileImage(t *testing.T) {
	const prefix = "private/images/group-self/upload-entity/photo/"
	const saved = "/api/media/private?key=" + prefix + "large.webp"
	for _, tc := range []struct {
		name, group, key, owner string
		status                  int
		lookup, allowed, failed bool
	}{
		{"thumbnail", "selected", prefix + "small.webp", "group-self", 0, true, true, false},
		{"medium", "selected", prefix + "medium.webp", "group-self", 0, true, true, false},
		{"saved size", "selected", prefix + "large.webp", "group-self", 0, true, true, false},
		{"original", "selected", prefix + "original", "group-self", 0, true, true, false},
		{"personal mode", "", prefix + "large.webp", "", 0, false, false, false},
		{"other profile references same URL", "selected", prefix + "small.webp", "group-other", 0, true, false, false},
		{"unsaved upload", "selected", "private/images/group-self/upload-entity/draft/small.webp", "group-self", 0, true, false, false},
		{"unknown variant", "selected", prefix + "other.webp", "group-self", 0, false, false, false},
		{"unrelated media", "selected", "private/documents/group-self/upload-entity/photo/original", "", 0, false, false, false},
		{"membership revoked or group disabled", "selected", prefix + "small.webp", "group-self", 403, true, false, false},
		{"missing group", "selected", prefix + "small.webp", "", 404, true, false, false},
		{"missing profile", "selected", prefix + "small.webp", "", 409, true, false, false},
		{"lookup unavailable", "selected", prefix + "small.webp", "", 503, true, false, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			user := bson.M{"userId": "account", "activeWorkspaceGroupId": tc.group}
			called := false
			allowed, err := workspaceProfileImage(user, policy.VariantURLs(tc.key), func(account, group string) (bson.M, int) {
				called = true
				if account != "account" || group != "selected" {
					t.Fatalf("unexpected workspace %q for account %q", group, account)
				}
				return bson.M{"userId": tc.owner, "profileStatus": "inactive", "images": bson.A{saved}}, tc.status
			})
			if called != tc.lookup || allowed != tc.allowed || (err != nil) != tc.failed {
				t.Fatalf("lookup=%t allowed=%t err=%v", called, allowed, err)
			}
		})
	}
}
