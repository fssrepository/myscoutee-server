package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/feedback/service"
	"net/http"
)

var Privacy = support.Binding{Name: "feedback-privacy", Credential: "COMMAND_TOKEN"}
var PurgeFeedback = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/feedback/feedback-privacy/purge-feedback", Operation: "purge-feedback"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PurgeFeedback.Register(mux, db, owner.PurgeFeedback); err != nil {
		return err
	}

	return nil
}
