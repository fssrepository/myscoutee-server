package controller

import (
	"encoding/json"
	"net/http"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func RegisterMethods(mux *http.ServeMux, a *auth.Auth, demo *mongo.Database) {
	handle := func(route string, handler func(http.ResponseWriter, *http.Request, account.Accounts, *account.Principal, string)) {
		mux.HandleFunc(route, a.Require(func(w http.ResponseWriter, r *http.Request, ac account.Accounts, p *account.Principal) {
			uid, _ := p.User["userId"].(string)
			if uid == "" {
				w.WriteHeader(401)
				return
			}
			handler(w, r, ac, p, uid)
		}))
	}
	handle("GET /payment-methods", listCards)
	handle("POST /payment-methods/summary-currency", summaryCurrency)
	handle("POST /payment-methods/registrations", beginRegistration)
	handle("GET /payment-methods/history", history)
	handle("POST /payment-methods/history/cash", recordReceipt)
	handle("DELETE /payment-methods/history/cash/{paymentId}", deleteReceipt)
	handle("POST /payment-methods/history/{paymentId}/refund-request", requestRefund)
	handle("POST /payment-methods/history/{paymentId}/refund-approve", approveRefund)
	// The static /registrations/ prefix must win over the card's /history suffix.
	handle("GET /payment-methods/{paymentMethodId}/{operation}", func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, uid string) {
		if r.PathValue("operation") != "history" {
			http.NotFound(w, r)
			return
		}
		history(w, r, a, p, uid)
	})
	handle("GET /payment-methods/registrations/{registrationId}", refreshRegistration)
	handle("DELETE /payment-methods/{paymentMethodId}", deleteCard)
	mux.HandleFunc("POST /payment-methods/registrations/callback", func(w http.ResponseWriter, r *http.Request) {
		if !service.SimulatorCallbackAuthorized(r.Header.Get("Authorization")) {
			w.WriteHeader(401)
			return
		}
		var req struct {
			RegistrationID string `json:"registrationId"`
			Status         string `json:"status"`
		}
		if json.NewDecoder(r.Body).Decode(&req) != nil {
			w.WriteHeader(400)
			return
		}
		_, status := service.CardRegistration(r.Context(), demo, "", req.RegistrationID, true, &req.Status)
		w.WriteHeader(status)
	})
}

func methodPage(r *http.Request, defaultSize int) (int, int, bool) {
	q := r.URL.Query()
	number := func(name string, d int) (int, bool) {
		if q.Get(name) == "" {
			return d, true
		}
		i, err := strconv.ParseInt(q.Get(name), 10, 32)
		return int(i), err == nil
	}
	page, p := number("page", 0)
	size, s := number("size", defaultSize)
	return page, size, p && s
}
func history(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	page, size, ok := methodPage(r, 20)
	if !ok {
		w.WriteHeader(400)
		return
	}
	q := r.URL.Query()
	result, status := service.PaymentHistory(r.Context(), a.DB, uid, r.PathValue("paymentMethodId"), q.Get("direction"), q.Get("counterpartyUserId"), page, size)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func listCards(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	page, size, ok := methodPage(r, 6)
	if !ok {
		w.WriteHeader(400)
		return
	}
	result, status := service.SavedCards(r.Context(), a.DB, uid, a.Demo, page, size)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func summaryCurrency(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal, _ string) {
	var req struct {
		Currency string `json:"currency"`
	}
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	if status := service.SelectCurrency(r.Context(), a.DB, p.User, req.Currency); status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, req)
}
func beginRegistration(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	var req struct {
		Provider string `json:"provider"`
		Replaces string `json:"replacesPaymentMethodId"`
	}
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, failure := service.BeginRegistration(r.Context(), a.DB, uid, a.Demo, req.Provider, req.Replaces)
	if failure != nil {
		paymentFailure(w, failure)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func refreshRegistration(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	result, status := service.CardRegistration(r.Context(), a.DB, uid, r.PathValue("registrationId"), a.Demo, nil)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func deleteCard(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	w.WriteHeader(service.DeleteCard(r.Context(), a.DB, uid, r.PathValue("paymentMethodId"), a.Demo))
}

func requestRefund(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	result, status := service.RequestRefund(r.Context(), a.DB, a.Roles().Outbox, uid, r.PathValue("paymentId"), false)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func approveRefund(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	result, status := service.ApproveRefund(r.Context(), a.DB, a.Roles().Outbox, uid, r.PathValue("paymentId"), a.Demo)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}

func recordReceipt(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	var req service.CashReceiptRequest
	if json.NewDecoder(r.Body).Decode(&req) != nil {
		w.WriteHeader(400)
		return
	}
	result, status := service.RecordCashReceipt(r.Context(), a.DB, a.Roles().Outbox, uid, req)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func deleteReceipt(w http.ResponseWriter, r *http.Request, a account.Accounts, _ *account.Principal, uid string) {
	result, status := service.DeleteCashReceipt(r.Context(), a.DB, uid, r.PathValue("paymentId"))
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
