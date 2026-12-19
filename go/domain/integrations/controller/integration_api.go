package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	operator "github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	registryconfig "github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"net/http"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/domain/integrations/config"
	base "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/controller"
	"github.com/fssrepository/myscoutee-server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func Register(bind base.Bind, client redis.Client, store media.ObjectStore) {
	for _, kind := range []string{"asset", "event", "campaign"} {
		bind("POST /integrations/v1/"+kind+"s", importBatch(kind, client, store))
	}
	registerReads(bind)
	for path, kind := range map[string]operator.ReportKind{"measurements": operator.MeasurementReports, "revenue-reports": operator.RevenueReports} {
		bind("GET /integrations/v1/query/operator/"+path, func(c *config.Client, r *http.Request) (bson.M, int) {
			if !c.Operator || !c.AccessMode.AllowsRead() {
				return nil, 403
			}
			q := r.URL.Query()
			s := operator.OperatorRegistry{DB: c.Accounts.DB, Config: registryconfig.Load(c.Accounts.Demo)}
			return s.Reports(r.Context(), kind, q.Get("status"), q.Get("page"), q.Get("size"))
		})
	}
	bind("POST /integrations/v1/groups/{groupId}/invites", participantInvites("community", "groupId"))
	bind("POST /integrations/v1/events/{eventId}/invites", participantInvites("event", "eventId"))
	bind("GET /integrations/v1/events/{eventId}", func(c *config.Client, r *http.Request) (bson.M, int) {
		if c.Admin || c.Operator {
			return nil, 403
		}
		return service.Event(r.Context(), c.Accounts.DB, c.OwnerUserID, r.PathValue("eventId"))
	})
	bind("GET /integrations/v1/events/{eventId}/encounters", func(c *config.Client, r *http.Request) (bson.M, int) {
		if c.Admin || c.Operator {
			return nil, 403
		}
		q := r.URL.Query()
		number := func(name string, fallback int) (int, error) {
			if raw := q.Get(name); raw != "" {
				n, e := strconv.ParseInt(raw, 10, 32)
				return int(n), e
			}
			return fallback, nil
		}
		offset, err := number("offset", 0)
		if err != nil {
			return nil, 400
		}
		limit, err := number("limit", 1000)
		if err != nil {
			return nil, 400
		}
		return service.Encounters(r.Context(), c.Accounts.DB, c.OwnerUserID, r.PathValue("eventId"), offset, limit)
	})
}

func participantInvites(kind, key string) base.ClientHandler {
	return func(c *config.Client, r *http.Request) (bson.M, int) {
		if c.Admin || c.Operator {
			return nil, 403
		}
		var request struct {
			IDs []string `json:"participantIds"`
		}
		if json.NewDecoder(r.Body).Decode(&request) != nil {
			return nil, 400
		}
		return service.CreateParticipantInvites(r.Context(), c.Accounts.DB, c.Profile, c.OwnerUserID, kind, r.PathValue(key), request.IDs)
	}
}
