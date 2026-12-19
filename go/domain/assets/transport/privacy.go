package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/assets/service"
	"net/http"
)

var Privacy = support.Binding{Name: "asset-privacy", Credential: "COMMAND_TOKEN"}
var PurgeRemainingAssetRequests = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/assets/asset-privacy/purge-remaining-asset-requests", Operation: "purge-remaining-asset-requests"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PurgeRemainingAssetRequests.Register(mux, db, owner.PurgeRequests); err != nil {
		return err
	}

	return registerOwned(mux, db)
}
