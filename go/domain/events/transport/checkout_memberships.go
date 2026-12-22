package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
)

var CheckoutMemberships = support.Binding{Name: "checkout-memberships", Credential: "COMMAND_TOKEN"}

const checkoutRoot = "/_internal/v1/events/checkout-memberships/"

type membershipCommand struct {
	Scope support.JobScope `json:"scope"`
	User  string           `json:"userId,omitempty"`
	Event string           `json:"eventId,omitempty"`
	Now   string           `json:"nowIso,omitempty"`
}

func RegisterMemberships(mux *http.ServeMux, db bootstrap.Databases, registries []*jobs.NotificationRuleRegistry, finish func(context.Context, jobs.JobRule) error, expire func(context.Context, jobs.JobRule, string, string, string) error) error {
	for _, op := range []string{"cancellations", "expire"} {
		handler, err := CheckoutMemberships.Protect(support.Command(db, 2<<20, "CHECKOUT_MEMBERSHIPS_OUTCOME_UNKNOWN", func(ctx context.Context, database *mongo.Database, q membershipCommand) (any, error) {
			if !q.Scope.Valid() || !*q.Scope.Active {
				return nil, support.ErrInvalid
			}
			key := "event-cancellation"
			if op == "expire" {
				key = "event-checkout-basket-purge"
				if q.User == "" || q.Event == "" || q.Now == "" || util.Length(q.User) > 512 || util.Length(q.Event) > 512 || util.Length(q.Now) > 128 {
					return nil, support.ErrInvalid
				}
			}
			for _, registry := range registries {
				if registry.DB != database {
					continue
				}
				groups, err := registry.ConfiguredGroups(ctx, key)
				if err != nil {
					return nil, err
				}
				for _, job := range groups {
					if job.Group == nil && q.Scope.GroupID == nil || job.Group != nil && q.Scope.GroupID != nil && *job.Group == *q.Scope.GroupID {
						if op == "expire" {
							err = expire(ctx, job, q.Event, q.User, q.Now)
						} else {
							err = finish(ctx, job)
						}
						return support.Receipt{Completed: true}, err
					}
				}
			}
			return nil, support.ErrInvalid
		}))
		if err != nil {
			return err
		}
		mux.Handle("POST "+checkoutRoot+op, handler)
	}
	return nil
}
func SendMembership(ctx context.Context, remote support.Remote, group *string, id, uid, now string) error {
	active := true
	q := membershipCommand{support.JobScope{Active: &active, GroupID: group}, uid, id, now}
	op := "cancellations"
	if id != "" || uid != "" || now != "" {
		op = "expire"
	}
	var r support.Receipt
	if err := remote.Post(ctx, checkoutRoot+op, "checkout-memberships."+op, 2<<20, 8<<20, q, &r); err != nil {
		return err
	}
	if !r.Completed {
		return support.ErrInvalid
	}
	return nil
}
