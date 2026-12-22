package controller

import (
	"cmp"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strconv"
	"strings"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/api"
	telemetry "github.com/fssrepository/myscoutee-base/server/go/domain/administration/service"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	notify "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/api"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/affinity/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
)

func RegisterParams(mux *http.ServeMux, authn *auth.Auth, labels map[*mongo.Database]*localization.Cache, client redis.Client) {
	handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		var q dto.AdminParamsRequest
		action := ""
		if r.Method == http.MethodGet {
			q.AdminUserID = r.URL.Query().Get("adminUserId")
		} else {
			action = "save"
			if err := json.NewDecoder(r.Body).Decode(&q); err != nil && err != io.EOF {
				w.WriteHeader(400)
				return
			}
		}
		if key := r.PathValue("sectionKey"); key != "" {
			q.SectionKey = key
			action = "history"
			if r.Method == http.MethodPost {
				action = "revert"
			}
		}
		ctx := r.Context()
		actor, status := admin.ResolveAdmin(ctx, a, p, q.AdminUserID)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		group := actor.Group
		if r.URL.Path == "/admin/affinity-recompute/metrics" {
			bootstrap.JSON(w, 200, service.RecomputeMetrics(a.Demo, group))
			return
		}
		key := "default"
		if group != nil {
			key = *group
		}
		author := strings.TrimSpace(q.AdminUserID)
		// Java sends English defaults with separate translation keys.
		messages := labels[a.DB].Messages(r.Context(), "en").Bundle("en", "", "").Data
		params := service.AdminParams{DB: a.DB, Group: group, Labels: messages,
			Record: func(section, kind string, version int32) {
				n := int64(1)
				telemetry.Record(ctx, client, a.Demo, group, api.AdminTelemetryEvent{EventKey: "admin.params.changed", Domain: "jobs", EntityID: key + ":" + section, ActorUserID: cmp.Or(author, "system"), Amount: &n, Tags: map[string]string{"sectionKey": section, "version": strconv.Itoa(int(version)), "changeKind": kind}})
			},
			Notify: func(section, summary string, version int32) error {
				return notifyParams(ctx, a, messages, key, author, section, summary, version)
			},
		}
		out, code := params.Execute(ctx, action, q)
		if code != 200 {
			w.WriteHeader(code)
			return
		}
		bootstrap.JSON(w, 200, out)
	})
	mux.HandleFunc("GET /admin/affinity-recompute/metrics", handle)
	mux.HandleFunc("GET /admin/params", handle)
	mux.HandleFunc("POST /admin/params", handle)
	mux.HandleFunc("GET /admin/params/{sectionKey}/history", handle)
	mux.HandleFunc("POST /admin/params/{sectionKey}/revert", handle)
}

func notifyParams(ctx context.Context, a account.Accounts, messages map[string]string, key, actor, section, summary string, version int32) error {
	var emails []string
	if !a.Demo {
		emails = a.Settings.AdminEmails()
	}
	recipients, err := admin.OtherAdmins(ctx, a.DB, a.Demo, emails, actor)
	if err != nil || len(recipients) == 0 {
		return err
	}
	label := messages["admin.params.section."+section]
	text := strings.NewReplacer("{section}", label, "{actor}", cmp.Or(actor, "system")).Replace(messages["admin.params.notification.saved"])
	_, err = a.Roles().Outbox.Enqueue(ctx, notify.NotificationIntent{Type: "admin-params-changed", EntityType: "config", EntityID: key + ":" + section, RecipientScope: "admins", RecipientUserIDs: recipients, Title: messages["notification.kind.admin-params-changed.title"], Body: text, ClickURL: "/admin", IconURL: "/assets/logo/heart.webp", BadgeURL: "/assets/logo/heart.webp", Tag: "admin-params-" + section,
		Payload: map[string]string{"sectionKey": section, "sectionLabel": label, "version": strconv.Itoa(int(version)), "summary": summary, "recomputeScope": "config"}, CreatedUser: actor})
	return err
}
