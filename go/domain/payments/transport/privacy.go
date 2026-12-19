package transport

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	owner "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"net/http"
)

var Privacy = support.Binding{Name: "payment-privacy", Credential: "COMMAND_TOKEN"}
var PurgePayerRecords = support.PrivacyAction{Binding: Privacy, Path: "/_internal/v1/payments/payment-privacy/purge-payer-records", Operation: "purge-payer-records"}

func RegisterPrivacy(mux *http.ServeMux, db bootstrap.Databases) error {

	if err := PurgePayerRecords.Register(mux, db, owner.PurgePayerRecords); err != nil {
		return err
	}

	return nil
}
