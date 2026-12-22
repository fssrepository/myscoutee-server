package transport

import (
	"context"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

var OperationalTelemetry = support.Binding{Name: "operational-telemetry", Credential: "COMMAND_TOKEN"}

const signalPath = "/_internal/v1/administration/operational-telemetry/projection-inputs"

type signalCommand struct {
	Signal admin.ProjectionSignal `json:"signal"`
}
type receipt struct {
	Handled bool `json:"handled"`
}

func RegisterSignals(mux *http.ServeMux, db bootstrap.Databases) error {
	handler, err := OperationalTelemetry.Protect(support.Command(db, 65536, "TELEMETRY_OUTCOME_UNKNOWN", func(ctx context.Context, database *mongo.Database, q signalCommand) (any, error) {
		if !q.Signal.Valid() {
			return nil, support.ErrInvalid
		}
		return receipt{true}, admin.SignalProjectionInputs(ctx, database, q.Signal)
	}))
	if err == nil {
		mux.Handle("POST "+signalPath, handler)
	}
	return err
}
func SendSignal(ctx context.Context, remote support.Remote, signal admin.ProjectionSignal) error {
	var r receipt
	if !signal.Valid() {
		return support.ErrInvalid
	}
	if err := remote.Post(ctx, signalPath, "operational-telemetry.projection-inputs", 65536, 16384, signalCommand{signal}, &r); err != nil {
		return err
	}
	if !r.Handled {
		return support.ErrInvalid
	}
	return nil
}
