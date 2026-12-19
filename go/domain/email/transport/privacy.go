package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/email/service"
	"net/http"
)

var Privacy = support.Binding{Name: "email-privacy", Credential: "COMMAND_TOKEN"}
var PurgeDeliveryData = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/email/email-privacy/purge-delivery-data", Operation: "purge-delivery-data"}
var AnonymizeAuthors = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/email/email-privacy/anonymize-authors", Operation: "anonymize-authors"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PurgeDeliveryData.Register(mux, db, owner.PurgeDeliveryData); err != nil {
		return err
	}
	if err := AnonymizeAuthors.Register(mux, db, owner.AnonymizeAuthors); err != nil {
		return err
	}

	return nil
}
