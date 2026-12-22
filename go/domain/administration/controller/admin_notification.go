package controller

import (
	"context"
	"encoding/json"
	"errors"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/service"
	eventapi "github.com/fssrepository/myscoutee-server/go/domain/events/controller"
	events "github.com/fssrepository/myscoutee-server/go/domain/events/service"
	payments "github.com/fssrepository/myscoutee-server/go/domain/payments/service"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"io"
	"log"
	"net/http"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-base/server/go/domain/notifications/document"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
	notify "github.com/fssrepository/myscoutee-server/go/domain/notifications/service"
)

func RegisterNotifications(parent context.Context, mux *http.ServeMux, authn *auth.Auth, registries []*jobs.NotificationRuleRegistry, deletions []media.MediaDeletionWorker, chats chat.ChatState, labels map[*mongo.Database]*localization.Cache) {
	handle := authn.Require(func(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
		q := r.URL.Query()
		var input struct {
			AdminUserID string                            `json:"adminUserId"`
			Rules       []document.NotificationRuleConfig `json:"rules"`
		}
		if r.Method == http.MethodPost {
			if err := json.NewDecoder(r.Body).Decode(&input); err != nil && err != io.EOF {
				w.WriteHeader(400)
				return
			}
		} else {
			input.AdminUserID = q.Get("adminUserId")
		}
		actor, status := admin.ResolveAdmin(r.Context(), a, p, input.AdminUserID)
		if status != 200 {
			w.WriteHeader(status)
			return
		}
		for _, registry := range registries {
			if registry.DB != a.DB {
				continue
			}
			center := notify.AdminNotifications{Registry: registry, Group: actor.Group}
			var data bson.M
			var err error
			if key := r.PathValue("ruleKey"); key != "" && r.Method == http.MethodPost {
				data, err = runNotification(r.Context(), parent, center, actor.User.ID, strings.TrimSpace(key), a.Roles().Outbox, deletions, chats, labels[a.DB])
			} else if r.Method == http.MethodPost {
				data, status = center.Save(r.Context(), actor.User.ID, q.Get("filter"), input.Rules)
				if status != 200 {
					w.WriteHeader(status)
					return
				}
			} else if key := r.PathValue("ruleKey"); key != "" {
				data, err = center.Runtime(r.Context(), key)
			} else {
				data, err = center.State(r.Context(), q.Get("filter"))
			}
			if err != nil {
				w.WriteHeader(503)
				return
			}
			if data == nil {
				w.WriteHeader(200)
				return
			}
			bootstrap.JSON(w, 200, data)
			return
		}
		w.WriteHeader(403)
	})
	mux.HandleFunc("GET /admin/notifications", handle)
	mux.HandleFunc("POST /admin/notifications", handle)
	mux.HandleFunc("GET /admin/notifications/{ruleKey}/runtime", handle)
	mux.HandleFunc("POST /admin/notifications/{ruleKey}/run", handle)
}

func runNotification(ctx, parent context.Context, center notify.AdminNotifications, actor, key string, outbox jobs.Outbox, deletions []media.MediaDeletionWorker, chats chat.ChatState, labels *localization.Cache) (bson.M, error) {
	labels = labels.Messages(ctx, "en")
	job := jobs.JobRule{Registry: center.Registry, Group: center.Group, Key: key}
	label := key
	// Run details are shared history. Store the English catalog text expected by the clients.
	message := func(suffix string) string {
		name := "admin.jobs.run.detail." + suffix
		if text, ok := labels.Message("en", name); ok {
			return text
		}
		return name
	}
	response := func(status, detail, at string) bson.M {
		return bson.M{"ruleKey": key, "label": label, "affectedCount": 0, "status": status, "detail": detail, "ranAtIso": at}
	}
	skip := func(reason string) bson.M { return response("skipped", message(reason), util.ISO(time.Now())) }
	rule, err := job.Find(ctx)
	if err != nil {
		return nil, err
	}
	if rule == nil {
		return skip("rule.not.found"), nil
	}
	label = strings.TrimSpace(rule.Label)
	if rule.ManualRunEnabled == nil || !*rule.ManualRunEnabled {
		return skip("manual.disabled"), nil
	}
	if rule.Enabled == nil || !*rule.Enabled {
		return skip("manual.suspended"), nil
	}
	run, err := job.Begin(ctx, jobs.ManualJob, message("manual.requested"), actor, time.Now())
	if err != nil {
		return nil, err
	}
	if run == nil {
		return skip("manual.busy"), nil
	}
	if job.Group != nil {
		outbox.Group = *job.Group
	}
	var detail string
	var work func() error
	switch key {
	case media.DeletionJob:
		detail = "media.deletion.started"
		for _, worker := range deletions {
			if worker.Registry == center.Registry {
				worker.Group = job.Group
				work = func() error { return worker.Run(parent, actor, run.Started) }
				break
			}
		}
	case payments.RateRule:
		detail = message("exchange.started")
		work = func() error { return payments.RefreshExchangeRates(parent, outbox, job.Group, run) }
	case events.RandomRule:
		detail = message("matched.started")
		work = func() error {
			syncChat := eventapi.RoomChat(chats.Chats(outbox.DB, outbox.Demo, outbox.Firebase, nil))
			_, err := run.ClaimPending(parent)
			var plans, count int
			if err == nil {
				err = run.Progress(parent, 1, message("loading.published"))
			}
			if err == nil {
				plans, count, err = eventapi.Scheduler().AssignRandomGroups(parent, outbox, run, syncChat)
			}
			if err != nil {
				restoreErr := run.RestorePending(parent, "admin.jobs.table.users")
				_, finishErr := run.Finish(parent, 0, "failed", message("matched.failed"))
				return errors.Join(err, restoreErr, finishErr)
			}
			result := strings.NewReplacer("{plans}", strconv.Itoa(plans), "{users}", strconv.Itoa(count)).Replace(message("generated"))
			_, err = run.Finish(parent, count, "completed", result)
			return err
		}
	}
	if work == nil {
		detail = message("action.no.manual.worker")
		updated, err := run.Finish(parent, 0, "skipped", detail)
		at := util.ISO(time.Now())
		if updated != nil && updated.RunState != nil {
			at = updated.RunState.LastRunAtISO
		}
		return response("skipped", detail, at), err
	}
	go func() {
		if err := work(); err != nil && parent.Err() == nil {
			log.Printf("Manual notification job %s failed", key)
		}
	}()
	return response("running", detail, util.ISO(run.Started)), nil
}
