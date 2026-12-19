package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
)

var Privacy = support.Binding{Name: "global-identity-privacy", Credential: "COMMAND_TOKEN"}
var PreparePurgeUnlink = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/operator/global-identity-privacy/prepare-purge-unlink", Operation: "prepare-purge-unlink"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PreparePurgeUnlink.Register(mux, db, func(ctx context.Context, db *mongo.Database, user string) error {
		p, _ := support.Verified(ctx)
		return owner.PreparePurgeUnlink(ctx, db, user, p.Mode == support.Demo)
	}); err != nil {
		return err
	}

	return nil
}
