package controller

import (
	"encoding/json"
	"io"
	"net/http"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
)

func registerContacts(mux *http.ServeMux, authn *auth.Auth) {
	mux.HandleFunc("GET /navigator/contacts", authn.Require(contacts))
	mux.HandleFunc("PUT /navigator/contacts", authn.Require(contacts))
	mux.HandleFunc("DELETE /navigator/contacts/{contactId}", authn.Require(contacts))
	mux.HandleFunc("GET /navigator/contacts/{userId}/profile", authn.Require(contactProfile))
	mux.HandleFunc("GET /navigator/contacts/chat-access", authn.Require(chatAccess))
	mux.HandleFunc("PUT /navigator/contacts/{userId}/chat-access", authn.Require(chatAccess))
}
func contacts(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	id, _ := p.User["userId"].(string)
	var rows []dto.NavigatorContact
	var err error
	if r.Method == http.MethodGet {
		rows, err = service.NavigatorContacts(r.Context(), a.DB, id)
	} else {
		var body struct {
			Contacts []dto.NavigatorContact `json:"contacts"`
		}
		if e := json.NewDecoder(r.Body).Decode(&body); e != nil && e != io.EOF {
			w.WriteHeader(400)
			return
		}
		rows, err = service.SaveContacts(r.Context(), a.DB, id, body.Contacts, r.PathValue("contactId"))
	}
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, rows)
}
func contactProfile(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	result, err := service.ContactProfile(r.Context(), a.DB, p.User, r.PathValue("userId"))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func chatAccess(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	id, _ := p.User["userId"].(string)
	if r.Method == http.MethodPut {
		var body dto.ContactChatAccessCommand
		if json.NewDecoder(r.Body).Decode(&body) != nil {
			w.WriteHeader(400)
			return
		}
		if status := service.ChangeChatAccess(r.Context(), a.Roles().Outbox, id, r.PathValue("userId"), body); status != 200 {
			w.WriteHeader(status)
			return
		}
	}
	result, status := service.ChatAccessSnapshot(r.Context(), a.DB, id)
	if status != 200 {
		w.WriteHeader(status)
		return
	}
	bootstrap.JSON(w, 200, result)
}
