package service

import "testing"

func TestDeleteOnlyEditorUploadsInCurrentStore(t *testing.T) {
	for group, demo := range map[string]bool{"private/images/editor/image/set": false, "images/editor/image/set": false, "public/demo/images/editor/image/set": true} {
		if !ownsArticleUpload(group, "editor", demo) || ownsArticleUpload(group, "edit", demo) || ownsArticleUpload(group, "editor", !demo) {
			t.Fatalf("incorrect deletion scope for %s", group)
		}
	}
	if ownsArticleUpload("public/branding/images/editor/image/set", "editor", false) {
		t.Fatal("branding asset treated as editor upload")
	}
}
