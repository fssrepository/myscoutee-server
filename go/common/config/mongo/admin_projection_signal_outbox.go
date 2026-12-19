package mongo

import (
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"strconv"
	"strings"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"github.com/fssrepository/myscoutee-server/go/common/delivery"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
)

type projectionState struct {
	Derived          int64 `bson:"derivedRevision"`
	Queues           int64 `bson:"queuesRevision"`
	DeliveredDerived int64 `bson:"deliveredDerivedRevision"`
	DeliveredQueues  int64 `bson:"deliveredQueuesRevision"`
}

type projectionOutbox struct {
	registry   *jobs.NotificationRuleRegistry
	producer   string
	collection *mongo.Collection
	retry      *delivery.OutboundRetryQueue
	signal     func(context.Context, *mongo.Database, admin.ProjectionSignal) error
}

func StartProjectionSignals(ctx context.Context, db bootstrap.Databases, registries []*jobs.NotificationRuleRegistry, worker *delivery.OutboundRetryWorker) error {
	ms, err := strconv.ParseInt(util.FirstNonBlank(os.Getenv("ADMIN_STATS_SIGNAL_PUSH_DELAY_MS"), "3600000"), 10, 64)
	if err != nil || ms <= 0 || ms > int64((1<<63-1)/time.Millisecond) {
		return errors.New("invalid admin statistics delivery delay")
	}
	for _, p := range []struct{ name, collection string }{
		{"affinity", "affinityAdminSignalOutbox"}, {"events", "eventAdminSignalOutbox"}, {"notifications", "notificationAdminSignalOutbox"},
	} {
		var boxes []*projectionOutbox
		for _, registry := range registries {
			stream := db.Changes[registry.DB]
			box := &projectionOutbox{registry: registry, producer: p.name, collection: registry.DB.Collection(p.collection), signal: admin.SignalProjectionInputs}
			queue, err := worker.Register(stream, registry, p.collection+"Retries", "admin-projection-signal", box.redeliver, nil)
			if err != nil {
				return err
			}
			box.retry = queue
			switch p.name {
			case "affinity":
				box.watch(stream, "derived", []string{"userAffinityEdges", "userRates"}, nil, "derivedRevision")
				box.watch(stream, "queues", []string{"affinityRecomputeTasks"}, nil, "queuesRevision")
			case "events":
				box.watch(stream, "derived", []string{"activityMembers"}, nil, "derivedRevision")
			case "notifications":
				box.watch(stream, "queues", []string{"notificationOutbox"}, nil, "queuesRevision")
				box.watch(stream, "jobs", []string{"notificationRuleConfigs"}, []string{"baseGroupId", "ruleKey", "runState.lastRunStatus"}, "queuesRevision")
			}
			boxes = append(boxes, box)
		}
		go func() {
			delay := time.Duration(ms) * time.Millisecond
			timer := time.NewTimer(delay)
			defer timer.Stop()
			for {
				select {
				case <-ctx.Done():
					return
				case <-timer.C:
					for _, box := range boxes {
						if err := box.flush(ctx); err != nil && ctx.Err() == nil {
							log.Printf("Pending admin statistics delivery for %s", box.producer)
						}
					}
					timer.Reset(delay)
				}
			}
		}()
	}
	return nil
}

func (b *projectionOutbox) watch(stream *changes.Changes, name string, collections, fields []string, revision string) {
	stream.Watch(changes.Subscription{Name: b.producer + "-admin-" + name, Collections: collections, Fields: fields, Run: func(ctx context.Context) (time.Time, error) {
		_, err := b.collection.UpdateOne(ctx, bson.M{"_id": "inputs"}, bson.M{"$inc": bson.M{revision: int64(1)}}, options.UpdateOne().SetUpsert(true))
		return time.Time{}, err
	}})
}

// Match the Java TreeMap string used to identify a persisted delivery receipt.
func (s projectionState) pending(producer string) (string, bson.M) {
	payload := bson.M{}
	var values []string
	if s.Derived > s.DeliveredDerived {
		payload["DERIVED"] = s.Derived
		values = append(values, fmt.Sprintf("DERIVED=%d", s.Derived))
	}
	if s.Queues > s.DeliveredQueues {
		payload["QUEUES"] = s.Queues
		values = append(values, fmt.Sprintf("QUEUES=%d", s.Queues))
	}
	if len(values) == 0 {
		return "", nil
	}
	key := producer + "{" + strings.Join(values, ", ") + "}"
	return util.ReceiptID(key), payload
}

func (b *projectionOutbox) redeliver(ctx context.Context, task *delivery.OutboundRetryTask) error {
	return b.deliver(ctx, task.Request)
}

func (b *projectionOutbox) deliver(ctx context.Context, payload bson.M) error {
	revisions := map[string]int64{}
	receipt := bson.M{}
	for input, raw := range payload {
		var n int64
		switch v := raw.(type) {
		case int32:
			n = int64(v)
		case int64:
			n = v
		default:
			return delivery.PermanentFailure
		}
		if n < 1 {
			return delivery.PermanentFailure
		}
		switch input {
		case "DERIVED":
			receipt["deliveredDerivedRevision"] = n
		case "QUEUES":
			receipt["deliveredQueuesRevision"] = n
		default:
			return delivery.PermanentFailure
		}
		revisions[input] = n
	}
	if len(revisions) == 0 {
		return delivery.PermanentFailure
	}
	if err := b.signal(ctx, b.registry.DB, admin.ProjectionSignal{Producer: b.producer, Revisions: revisions}); err != nil {
		return err
	}
	_, err := b.collection.UpdateOne(ctx, bson.M{"_id": "inputs"}, bson.M{"$max": receipt})
	return err
}

func (b *projectionOutbox) flush(ctx context.Context) (err error) {
	state, err := store.One[projectionState](b.collection.FindOne(ctx, bson.M{"_id": "inputs"}))
	if state == nil || err != nil {
		return err
	}
	id, payload := state.pending(b.producer)
	if id == "" {
		return nil
	}
	if owned, err := b.retry.Contains(ctx, id); err != nil || owned {
		return err
	}
	key := b.producer + "-admin-signals"
	groups, err := b.registry.ConfiguredGroups(ctx, key)
	if err != nil {
		return err
	}
	var runs []*jobs.JobRun
	var claims []delivery.JobRun
	started := time.Now()
	count, status, detail := 0, "failed", "Statistics delivery could not start."
	defer func() {
		for _, run := range runs {
			if _, finishErr := run.Finish(ctx, count, status, detail); finishErr != nil {
				err = errors.Join(err, finishErr)
			}
		}
	}()
	for _, group := range groups {
		run, err := group.Begin(ctx, jobs.ScheduledJob, "Statistics delivery started.", key, started)
		if err != nil {
			return err
		}
		if run != nil {
			runs = append(runs, run)
			claims = append(claims, delivery.JobRun{RuleKey: key, GroupID: group.Group, StartedAtISO: util.ISO(started)})
		}
	}
	if len(runs) == 0 {
		return nil
	}
	startedHere, err := b.retry.StartOriginal(ctx, id, payload, claims, started)
	if err != nil {
		return err
	}
	if !startedHere {
		status, detail = "completed", "Statistics delivery already owned by another run."
		return nil
	}
	err = b.deliver(ctx, payload)
	if err == nil {
		err = b.retry.OriginalSucceeded(ctx, id, time.Now())
	}
	if err != nil {
		detail = "Delivery failed; retry worker owns subsequent attempts."
		return b.retry.Failed(ctx, id, payload, claims, err, time.Now(), 1)
	}
	count, status, detail = 1, "completed", "Statistics delivered."
	return nil
}
