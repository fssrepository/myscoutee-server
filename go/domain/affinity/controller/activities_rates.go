package controller

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"net/http"
	"strconv"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	profiles "github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
)

func Register(mux *http.ServeMux, a *auth.Auth, client redis.Client) {
	mux.HandleFunc("POST /user-rates/sync", a.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		syncRates(w, r, a, p, client)
	}))
	mux.HandleFunc("GET /activities/rates", a.Require(rates))
	mux.HandleFunc("GET /activities/rates/page", a.Require(ratePage))
}
func rates(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	params := r.URL.Query()
	if !params.Has("userId") {
		w.WriteHeader(400)
		return
	}
	result, err := service.QueryRates(r.Context(), a.DB, p.User, params.Get("campaignId"))
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
func ratePage(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	params := r.URL.Query()
	if !params.Has("userId") || !params.Has("mode") || !params.Has("direction") {
		w.WriteHeader(400)
		return
	}
	param := func(k string) *string {
		v := params.Get(k)
		if v == "" {
			return nil
		}
		return &v
	}
	q := dto.RateQuery{UserID: params.Get("userId"), Mode: params.Get("mode"), Direction: params.Get("direction"), Sort: param("sort"), SortDirection: param("sortDirection"), SecondaryFilter: param("secondaryFilter"), Cursor: param("cursor"), RangeStartISO: param("rangeStartIso"), RangeEndISO: param("rangeEndIso"), CampaignID: param("campaignId")}
	if v := param("limit"); v != nil {
		n, err := strconv.ParseInt(*v, 10, 32)
		if err != nil {
			w.WriteHeader(400)
			return
		}
		limit := int32(n)
		q.Limit = &limit
	}
	if v := param("socialBadgeEnabled"); v != nil {
		flag, err := strconv.ParseBool(*v)
		if err != nil {
			w.WriteHeader(400)
			return
		}
		q.SocialBadgeEnabled = &flag
	}
	result, err := service.QueryRatePage(r.Context(), a.DB, p.User, q, profiles.GameCard)
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, result)
}
