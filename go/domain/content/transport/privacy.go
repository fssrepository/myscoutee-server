package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	owner "github.com/fssrepository/myscoutee-server/go/domain/content/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
)

var Privacy = support.Binding{Name: "content-privacy", Credential: "COMMAND_TOKEN"}
var PurgeFeedback = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/content/content-privacy/purge-feedback", Operation: "purge-feedback"}
var PurgeReports = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/content/content-privacy/purge-reports", Operation: "purge-reports"}
var PurgeFeedViews = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/content/content-privacy/purge-feed-views", Operation: "purge-feed-views"}
var PurgeShareTokens = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/content/content-privacy/purge-share-tokens", Operation: "purge-share-tokens"}
var PurgeIdeaPosts = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/content/content-privacy/purge-idea-posts", Operation: "purge-idea-posts"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {
	var store media.ObjectStore
	if s := media.NewObjectStore(); s != nil {
		store = s
	}
	if err := PurgeFeedback.Register(mux, db, owner.PurgeFeedback); err != nil {
		return err
	}
	if err := PurgeReports.Register(mux, db, owner.PurgeReports); err != nil {
		return err
	}
	if err := PurgeFeedViews.Register(mux, db, owner.PurgeFeedViews); err != nil {
		return err
	}
	if err := PurgeShareTokens.Register(mux, db, owner.PurgeShareTokens); err != nil {
		return err
	}
	if err := PurgeIdeaPosts.Register(mux, db, func(ctx context.Context, db *mongo.Database, user string) error {
		p, _ := support.Verified(ctx)
		return owner.PurgeIdeaPosts(ctx, db, user, media.Storage{Store: store, Demo: p.Mode == support.Demo})
	}); err != nil {
		return err
	}

	return nil
}
