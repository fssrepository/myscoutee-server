package controller

import (
	"encoding/json"
	"net/http"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/content/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/content/service"
)

func RegisterPhotoFeed(mux *http.ServeMux, a *auth.Auth) {
	handle := a.Require(photoFeed)
	mux.HandleFunc("GET /activities/feed", handle)
	mux.HandleFunc("GET /activities/feed/events", handle)
	mux.HandleFunc("POST /activities/feed", handle)
	mux.HandleFunc("POST /activities/feed/page", handle)
	mux.HandleFunc("POST /activities/feed/seen", handle)
	mux.HandleFunc("DELETE /activities/feed/{id}", handle)
}

func photoFeed(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	uid, _ := p.User["userId"].(string)
	if uid == "" {
		w.WriteHeader(401)
		return
	}
	var out any
	var code int
	ctx := r.Context()
	switch r.Method {
	case http.MethodGet, http.MethodDelete:
		params := r.URL.Query()
		if !params.Has("userId") {
			w.WriteHeader(400)
			return
		}
		if r.Method == http.MethodDelete {
			out, code = service.RemoveFeedPost(ctx, a.DB, p.User, r.PathValue("id"))
			break
		}
		query := dto.FeedSync{PageSize: 10, Cursor: params.Get("cursor"), Status: params.Get("status")}
		if query.Status == "" {
			query.Status = "public"
		}
		if size := params.Get("pageSize"); size != "" {
			n, err := strconv.ParseInt(size, 10, 32)
			if err != nil {
				w.WriteHeader(400)
				return
			}
			query.PageSize = int32(n)
		}
		if r.Pattern == "GET /activities/feed/events" {
			out, code = service.FeedEvents(ctx, a.DB, p.User, query.PageSize, query.Cursor)
		} else {
			out, code = service.FeedPage(ctx, a.DB, p.User, query, false)
		}
	case http.MethodPost:
		if r.Pattern == "POST /activities/feed" {
			var input dto.FeedCreate
			if json.NewDecoder(r.Body).Decode(&input) != nil {
				w.WriteHeader(400)
				return
			}
			out, code = service.CreateFeedPost(ctx, a.DB, p.User, input)
		} else {
			var input dto.FeedSync
			if json.NewDecoder(r.Body).Decode(&input) != nil {
				w.WriteHeader(400)
				return
			}
			if r.Pattern == "POST /activities/feed/seen" {
				out, code = service.SaveFeedSeen(ctx, a.DB, p.User, input.PostIDs, 50)
			} else {
				out, code = service.FeedPage(ctx, a.DB, p.User, input, true)
			}
		}
	}
	if code != 200 {
		w.WriteHeader(code)
		return
	}
	bootstrap.JSON(w, 200, out)
}
