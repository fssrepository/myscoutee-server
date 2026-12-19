package controller

import (
	"context"
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	affinity "github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	conversations "github.com/fssrepository/myscoutee-server/go/domain/chat/service"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"io"
	"net/http"
	"strings"
)

func RegisterEventCheckout(mux *http.ServeMux, authn *auth.Auth, state chat.ChatState) {
	mux.HandleFunc("POST /activities/events/checkout/pay", authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var req service.EventPaymentRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, failure := service.PayEventCheckout(r.Context(), a.DB, a.Demo, p.User, a.Roles().Outbox, req, r.URL.Query().Get("provider"))
		if failure != nil {
			paymentFailure(w, failure)
			return
		}
		if result == nil {
			w.WriteHeader(200)
			return
		}
		if code := publishJoin(r.Context(), a, state, p.User, result); code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, result.Result)
	}))
	mux.HandleFunc("POST /activities/events/join", authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var req service.EventActionRequest
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, failure := service.JoinCheckout(r.Context(), a.DB, a.Demo, p.User, a.Roles().Outbox, req)
		if failure != nil {
			paymentFailure(w, failure)
			return
		}
		if code := publishJoin(r.Context(), a, state, p.User, result); code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, result.Result)
	}))
	handle := func(route string, verify func(*http.Request, account.Accounts) (bson.M, int)) {
		mux.HandleFunc("POST /payment/webhooks/"+route, func(w http.ResponseWriter, r *http.Request) {
			a := authn.Select(r)
			payment, status := verify(r, a)
			if status == 200 && payment != nil {
				user, joined, code := service.FulfillWebhook(r.Context(), a.DB, a.Demo, a.Roles().Outbox, payment)
				status = code
				if status == 200 && joined != nil {
					status = publishJoin(r.Context(), a, state, user, joined)
				}
			}
			w.WriteHeader(status)
		})
	}
	handle("stripe", func(r *http.Request, a account.Accounts) (bson.M, int) {
		body, err := io.ReadAll(io.LimitReader(r.Body, (2<<20)+1))
		if err != nil {
			return nil, 400
		}
		if len(body) > 2<<20 {
			return nil, 413
		}
		return service.StripeWebhook(r.Context(), a.DB, a.Demo, body, r.Header.Get("Stripe-Signature"))
	})
	handle("barion", func(r *http.Request, a account.Accounts) (bson.M, int) {
		if r.ParseForm() != nil {
			return nil, 400
		}
		id := strings.TrimSpace(r.Form.Get("PaymentId"))
		if id == "" {
			id = r.Form.Get("paymentId")
		}
		return service.BarionWebhook(r.Context(), a.DB, a.Demo, id)
	})
}

func publishJoin(ctx context.Context, a account.Accounts, state chat.ChatState, user bson.M, joined *events.JoinOutcome) int {
	if len(joined.Changed) == 0 {
		return 200
	}
	uid, _ := user["userId"].(string)
	if profiles.RefreshEventCounters(ctx, a.DB, append([]string{uid}, joined.Promoted...)) != nil {
		return 503
	}
	for _, id := range joined.Changed {
		if affinity.EventMembersChanged(ctx, a.DB, id, uid) != nil {
			return 503
		}
	}
	for _, notice := range joined.Notices {
		id, _ := notice.Event["sourceId"].(string)
		chats := state.Chats(a.DB, a.Demo, a.Config.FirebaseEnabled(), user)
		if conversations.SyncMainEventChat(ctx, chats, notice.Event, notice.Accepted) != nil || conversations.PostSystemMessage(ctx, chats, id, notice.MemberName+" joined the event.", "member-joined") != 200 || events.NotifyJoined(ctx, a.Roles().Outbox, notice, uid) != nil {
			return 503
		}
	}
	return 200
}
