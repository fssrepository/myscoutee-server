package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"net/http"
)

var Privacy = support.Binding{Name: "affinity-privacy", Credential: "COMMAND_TOKEN"}
var PurgeRatings = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/affinity/affinity-privacy/purge-ratings", Operation: "purge-ratings"}
var PurgeEdges = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/affinity/affinity-privacy/purge-edges", Operation: "purge-edges"}
var PurgeTasks = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/affinity/affinity-privacy/purge-tasks", Operation: "purge-tasks"}
var AnonymizeAuthors = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/affinity/affinity-privacy/anonymize-authors", Operation: "anonymize-authors"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PurgeRatings.Register(mux, db, owner.PurgeRatings); err != nil {
		return err
	}
	if err := PurgeEdges.Register(mux, db, owner.PurgeEdges); err != nil {
		return err
	}
	if err := PurgeTasks.Register(mux, db, owner.PurgeTasks); err != nil {
		return err
	}
	if err := AnonymizeAuthors.Register(mux, db, owner.AnonymizeAuthors); err != nil {
		return err
	}

	return nil
}
