package transport

import (
	"context"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
	"strings"
)

var cancellations = support.Binding{Name: "event-payment-cancellations", Credential: "COMMAND_TOKEN"}
var eventPayments = support.Binding{Name: "event-payments", Credential: "COMMAND_TOKEN"}
var baskets = support.Binding{Name: "checkout-baskets", Credential: "COMMAND_TOKEN"}

const paymentRoot = "/_internal/v1/payments/"

type paymentCommand struct {
	Actor  string           `json:"actorUserId,omitempty"`
	Users  []string         `json:"userIds,omitempty"`
	Scope  support.JobScope `json:"scope"`
	Source string           `json:"sourceId,omitempty"`
	User   string           `json:"userId,omitempty"`
	ID     string           `json:"paymentId,omitempty"`
	Stamp  string           `json:"stamp,omitempty"`
	Reason string           `json:"reason,omitempty"`
}
type basketResult struct {
	Resolved bool                `json:"resolved"`
	Value    *dto.CheckoutBasket `json:"value"`
}
type decision struct {
	Value *bool `json:"value"`
}

func (q paymentCommand) valid(op string) bool {
	if !q.Scope.Valid() || (!*q.Scope.Active && op != "queue") {
		return false
	}
	for _, v := range []string{q.Source, q.User, q.ID, q.Reason, q.Actor} {
		if util.Length(v) > 512 {
			return false
		}
	}
	switch op {
	case "queue":
		if q.Users == nil || len(q.Users) > 4096 || strings.TrimSpace(q.Actor) == "" || strings.TrimSpace(q.Source) == "" {
			return false
		}
		for _, id := range q.Users {
			if strings.TrimSpace(id) == "" || util.Length(id) > 512 {
				return false
			}
		}
		return true
	case "pending":
		return true
	case "complete", "acknowledge":
		return strings.TrimSpace(q.ID) != ""
	case "basket":
		return q.User != "" && q.Source != ""
	case "grant":
		return q.Source != "" && q.Stamp != "" && util.Length(q.Stamp) <= 128
	default:
		return strings.TrimSpace(q.Source) != ""
	}
}

func RegisterCheckout(mux *http.ServeMux, db bootstrap.Databases, routing jobs.Routing) error {
	owner := payments.LocalPayments{}
	for binding, ops := range map[support.Binding][]string{
		cancellations: {"queue", "pending", "event-pending", "participants", "eligible-users", "grant", "has-pending", "acknowledge"},
		eventPayments: {"complete"}, baskets: {"basket"},
	} {
		for _, op := range ops {
			handler, err := binding.Protect(support.Command(db, 2<<20, "EVENT_PAYMENT_CANCELLATIONS_UNAVAILABLE", func(ctx context.Context, database *mongo.Database, q paymentCommand) (any, error) {
				if !q.valid(op) {
					return nil, support.ErrInvalid
				}
				p, _ := support.Verified(ctx)
				box := jobs.Outbox{DB: database, Demo: p.Mode == support.Demo, Routing: routing}
				if q.Scope.GroupID != nil {
					box.Group = *q.Scope.GroupID
				}
				switch op {
				case "queue":
					return support.Receipt{Completed: true}, owner.Queue(ctx, box, q.Source, q.Users, q.Actor)
				case "basket":
					basket, err := payments.LoadBasket(ctx, database, q.User, q.Source)
					return basketResult{true, basket}, err
				case "complete", "acknowledge":
					row, err := payments.CancellationRecord(ctx, box, q.ID)
					if err != nil {
						return nil, err
					}
					if op == "complete" {
						err = owner.Complete(ctx, box, row, q.Reason)
					} else {
						err = owner.Acknowledge(ctx, box, row)
					}
					return support.Receipt{Completed: true}, err
				case "grant":
					return support.Receipt{Completed: true}, owner.Grant(ctx, box, q.Source, q.Stamp)
				case "participants", "eligible-users":
					users, err := owner.Users(ctx, box, q.Source, op == "eligible-users")
					if users == nil {
						users = []string{}
					}
					return users, err
				case "has-pending":
					value, err := owner.HasPending(ctx, box, q.Source)
					return decision{&value}, err
				default:
					if op == "pending" {
						q.Source = ""
					}
					rows, err := owner.Pending(ctx, box, q.Scope.GroupID, q.Source)
					values := make([]bson.M, 0, len(rows))
					for _, row := range rows {
						values = append(values, payments.CancellationView(row))
					}
					return values, err
				}
			}))
			if err != nil {
				return err
			}
			mux.Handle("POST "+paymentRoot+binding.Name+"/"+op, handler)
		}
	}
	return nil
}

type Checkout struct{ requests, refunds, baskets *support.Client }

func NewCheckout() (Checkout, error) {
	a, err := cancellations.Client()
	if err != nil {
		return Checkout{}, err
	}
	b, err := eventPayments.Client()
	if err != nil {
		return Checkout{}, err
	}
	c, err := baskets.Client()
	return Checkout{a, b, c}, err
}
func (c Checkout) call(ctx context.Context, box jobs.Outbox, op string, q paymentCommand, out any) error {
	active := op != "queue" || box.Group != ""
	q.Scope.Active = &active
	if box.Group != "" {
		q.Scope.GroupID = &box.Group
	}
	client, name := c.requests, cancellations.Name
	switch op {
	case "complete":
		client, name = c.refunds, eventPayments.Name
	case "basket":
		client, name = c.baskets, baskets.Name
	}
	if !q.valid(op) {
		return support.ErrInvalid
	}
	var receipt support.Receipt
	if out == nil {
		out = &receipt
	}
	if err := client.For(box.Demo).Post(ctx, paymentRoot+name+"/"+op, name+"."+op, 2<<20, 8<<20, q, out); err != nil {
		return err
	}
	if out == &receipt && !receipt.Completed {
		return support.ErrInvalid
	}
	return nil
}
func (c Checkout) Queue(ctx context.Context, box jobs.Outbox, id string, users []string, actor string) error {
	if len(users) == 0 {
		return nil
	}
	return c.call(ctx, box, "queue", paymentCommand{Source: id, Users: users, Actor: actor}, nil)
}
func (c Checkout) Pending(ctx context.Context, box jobs.Outbox, group *string, id string) ([]bson.M, error) {
	op := "pending"
	if id != "" {
		op = "event-pending"
	}
	var rows []bson.M
	if err := c.call(ctx, box, op, paymentCommand{Source: id}, &rows); err != nil {
		return nil, err
	}
	if rows == nil {
		return nil, support.ErrInvalid
	}
	for _, row := range rows {
		id, ok := row["id"].(string)
		if !ok || id == "" {
			return nil, support.ErrInvalid
		}
		row["_id"] = id
	}
	return rows, nil
}
func (c Checkout) Complete(ctx context.Context, box jobs.Outbox, row bson.M, reason string) error {
	id, _ := row["id"].(string)
	return c.call(ctx, box, "complete", paymentCommand{ID: id, Reason: reason}, nil)
}
func (c Checkout) Acknowledge(ctx context.Context, box jobs.Outbox, row bson.M) error {
	id, _ := row["id"].(string)
	return c.call(ctx, box, "acknowledge", paymentCommand{ID: id}, nil)
}
func (c Checkout) Users(ctx context.Context, box jobs.Outbox, id string, eligible bool) ([]string, error) {
	op := "participants"
	if eligible {
		op = "eligible-users"
	}
	var users []string
	err := c.call(ctx, box, op, paymentCommand{Source: id}, &users)
	if err == nil && users == nil {
		err = support.ErrInvalid
	}
	return users, err
}
func (c Checkout) Grant(ctx context.Context, box jobs.Outbox, id, stamp string) error {
	return c.call(ctx, box, "grant", paymentCommand{Source: id, Stamp: stamp}, nil)
}
func (c Checkout) HasPending(ctx context.Context, box jobs.Outbox, id string) (bool, error) {
	var answer decision
	if err := c.call(ctx, box, "has-pending", paymentCommand{Source: id}, &answer); err != nil {
		return false, err
	}
	if answer.Value == nil {
		return false, support.ErrInvalid
	}
	return *answer.Value, nil
}
func (c Checkout) Basket(box jobs.Outbox) func(context.Context, *mongo.Database, string, string) (*dto.CheckoutBasket, error) {
	return func(ctx context.Context, _ *mongo.Database, uid, id string) (*dto.CheckoutBasket, error) {
		var result basketResult
		if err := c.call(ctx, box, "basket", paymentCommand{User: uid, Source: id}, &result); err != nil {
			return nil, err
		}
		if !result.Resolved {
			return nil, support.ErrInvalid
		}
		return result.Value, nil
	}
}
