package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"net/http"
)

var Privacy = support.Binding{Name: "event-privacy", Credential: "COMMAND_TOKEN"}
var AnonymizeTicketAudit = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/events/event-privacy/anonymize-ticket-audit", Operation: "anonymize-ticket-audit"}
var PurgeFeedback = support.PrivacyAction{Binding: Privacy, Path: root + "purge-feedback", Operation: "purge-feedback"}
var PurgeLeaderboard = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/events/event-privacy/purge-leaderboard", Operation: "purge-leaderboard"}
var AnonymizeSchedulerMarkers = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/events/event-privacy/anonymize-scheduler-markers", Operation: "anonymize-scheduler-markers"}
var PurgeActivityMemberships = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/events/event-privacy/purge-activity-memberships", Operation: "purge-activity-memberships"}
var PurgeManagedEventAdminReferences = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/events/event-privacy/purge-managed-event-admin-references", Operation: "purge-managed-event-admin-references"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := AnonymizeTicketAudit.Register(mux, db, owner.AnonymizeTicketAudit); err != nil {
		return err
	}
	if err := PurgeLeaderboard.Register(mux, db, owner.PurgeLeaderboard); err != nil {
		return err
	}
	if err := AnonymizeSchedulerMarkers.Register(mux, db, owner.AnonymizeSchedulerMarkers); err != nil {
		return err
	}
	if err := PurgeActivityMemberships.Register(mux, db, owner.PurgeMember); err != nil {
		return err
	}
	if err := PurgeManagedEventAdminReferences.Register(mux, db, owner.PurgeManagedAdmins); err != nil {
		return err
	}

	return registerOwned(mux, db)
}
