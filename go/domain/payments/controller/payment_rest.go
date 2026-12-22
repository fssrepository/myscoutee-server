package controller

import (
	"encoding/json"
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	local "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
)

func Register(mux *http.ServeMux, a *auth.Auth, labels map[*mongo.Database]*local.Cache) {
	registerSimulator(mux, a)
	mux.HandleFunc("GET /activities/events/checkout/payment-audit", a.Require(paymentAudit))
	mux.HandleFunc("POST /activities/events/checkout/authorize", a.Require(authorize))
	mux.HandleFunc("POST /activities/events/pay", a.Require(pay))
	mux.HandleFunc("POST /activities/events/checkout", a.Require(checkout))
	mux.HandleFunc("POST /activities/events/checkout/promo-code/validate", a.Require(validatePromo(labels)))
	mux.HandleFunc("GET /activities/events/checkout/basket", a.Require(basket))
	mux.HandleFunc("POST /activities/events/checkout/basket", a.Require(saveBasket))
	mux.HandleFunc("POST /activities/events/checkout/state", a.Require(updateState))
}
func basket(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") || !q.Has("sourceId") {
		w.WriteHeader(400)
		return
	}
	uid, _ := p.User["userId"].(string)
	if uid == "" {
		w.WriteHeader(401)
		return
	}
	result, err := service.LoadBasket(r.Context(), a.DB, uid, q.Get("sourceId"))
	basketResponse(w, result, err)
}
func basketResponse(w http.ResponseWriter, result *dto.CheckoutBasket, err error) {
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if result == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func updateState(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req dto.CheckoutStateChange
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	if p.User["userId"] == nil {
		w.WriteHeader(401)
		return
	}
	result, err := service.UpdateBasketState(r.Context(), a.DB, p.User, req)
	basketResponse(w, result, err)
}

func saveBasket(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req dto.CheckoutRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, status := service.SaveBasket(r.Context(), a.DB, p.User, &req)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	basketResponse(w, result, nil)
}

func validatePromo(labels map[*mongo.Database]*local.Cache) func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal) {
	return func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var req struct {
			SourceID string `json:"sourceId"`
			Code     string `json:"code"`
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		result, status := service.ValidatePromo(r.Context(), a.DB, p.User, req.SourceID, req.Code)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		if !result.Valid {
			cache := labels[a.DB].Messages(r.Context(), r.Header.Get("Accept-Language"))
			lang := cache.Bundle("", r.Header.Get("Accept-Language"), "").Lang
			message, ok := cache.Message(lang, service.InvalidPromoKey)
			if !ok {
				message = "This promo code is not valid for this event."
			}
			result.Message = &message
		}
		bootstrap.JSON(w, 200, result)
	}
}

func checkout(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req dto.CheckoutRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, failure := service.Checkout(r.Context(), a.DB, p.User, a.Demo, req, r.URL.Query().Get("provider"))
	if failure != nil {
		paymentFailure(w, failure)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func paymentFailure(w http.ResponseWriter, failure *service.PaymentError) {
	if failure.Code != "" {
		bootstrap.JSON(w, failure.Status, failure)
	} else {
		w.WriteHeader(failure.Status)
	}
}

func paymentAudit(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	if !q.Has("userId") || !q.Has("sourceId") || !q.Has("paymentSessionId") {
		w.WriteHeader(400)
		return
	}
	uid, _ := p.User["userId"].(string)
	result, err := service.PaymentAudit(r.Context(), a.DB, uid, q.Get("sourceId"), q.Get("paymentSessionId"))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	if result == nil {
		w.WriteHeader(200)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func pay(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	q := r.URL.Query()
	var req dto.CheckoutRequest
	if !q.Has("paymentSessionId") || json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, failure := service.Pay(r.Context(), a.DB, p.User, a.Demo, req, q.Get("paymentSessionId"), q.Get("provider"))
	if failure != nil {
		paymentFailure(w, failure)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func authorize(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	var req dto.CheckoutRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, failure := service.AuthorizeCheckout(r.Context(), a.DB, p.User, a.Demo, req, r.URL.Query().Get("provider"), "", "client")
	if failure != nil {
		paymentFailure(w, failure)
		return
	}
	bootstrap.JSON(w, 200, result)
}
