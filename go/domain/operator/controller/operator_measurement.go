package controller

import (
	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"github.com/fssrepository/myscoutee-server/go/domain/operator/service"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"net/http"
	"strings"
)

func registerReports(mux *http.ServeMux, a *auth.Auth, labels map[*mongo.Database]*localization.Cache, configs map[bool]config.Registry) {
	handle := a.RequireOperator(func(w http.ResponseWriter, r *http.Request, accounts account.Accounts, p *account.Principal) {
		w.Header().Set("Cache-Control", "no-store")
		s := service.OperatorRegistry{DB: accounts.DB, Labels: labels[accounts.DB].Messages(r.Context(), r.Header.Get("Accept-Language")), Accept: r.Header.Get("Accept-Language"), Config: configs[accounts.Demo]}
		kind := service.MeasurementReports
		if strings.HasPrefix(r.URL.Path, "/operator/revenue") {
			kind = service.RevenueReports
		}
		var data bson.M
		code := 200
		switch {
		case r.URL.Path == "/operator/revenue/settlements":
			data, code = s.Settlements(r.Context(), r.URL.Query())
		case r.URL.Path == "/operator/revenue":
			data, code = service.Revenue(r.Context(), accounts.DB)
		case r.Method == "GET":
			q := r.URL.Query()
			data, code = s.Reports(r.Context(), kind, q.Get("status"), q.Get("page"), q.Get("size"))
		case r.PathValue("reportId") != "":
			data, code = s.Requeue(r.Context(), kind, r.PathValue("reportId"))
		case kind == service.RevenueReports:
			data = s.SynchronizeRevenue(r.Context(), true)
		default:
			data = s.SynchronizeMeasurements(r.Context(), true)
		}
		if code != 200 {
			bootstrap.Reject(w, r, code)
			return
		}
		bootstrap.JSON(w, code, data)
	})
	mux.HandleFunc("GET /operator/revenue", handle)
	mux.HandleFunc("GET /operator/revenue/settlements", handle)
	mux.HandleFunc("GET /operator/revenue/reports", handle)
	mux.HandleFunc("POST /operator/revenue/synchronize", handle)
	mux.HandleFunc("POST /operator/revenue/reports/{reportId}/requeue", handle)
	mux.HandleFunc("POST /operator/measurements/synchronize", handle)
	mux.HandleFunc("GET /operator/measurements/reports", handle)
	mux.HandleFunc("POST /operator/measurements/reports/{reportId}/requeue", handle)
}
