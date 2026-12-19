package controller

import (
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/events/service"
	"net/http"
	"strings"
	"time"
)

func exportCalendar(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	uid, _ := p.User["userId"].(string)
	if strings.TrimSpace(uid) == "" || uid == "anonymousUser" {
		w.WriteHeader(401)
		return
	}
	body, err := service.ExportCalendar(r.Context(), a.DB, p.User, time.Now())
	if err != nil {
		w.WriteHeader(503)
		return
	}
	w.Header().Set("Cache-Control", "private, no-store")
	if body == "" {
		w.WriteHeader(204)
		return
	}
	w.Header().Set("Content-Type", "text/calendar;charset=UTF-8")
	w.Header().Set("Content-Disposition", "attachment; filename=\"myscoutee-calendar.ics\"")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	_, _ = w.Write([]byte(body))
}
