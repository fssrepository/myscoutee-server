package delivery

import (
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"strconv"
	"time"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	notifications "github.com/fssrepository/myscoutee-server/go/domain/notifications/service"
)

// The process shares capacity across operations, groups and databases.
type OutboundRetryWorker struct {
	ctx   context.Context
	slots chan struct{}
	delay time.Duration
}

func NewWorker(ctx context.Context) (*OutboundRetryWorker, error) {
	workers, err := strconv.Atoi(util.FirstNonBlank(os.Getenv("OUTBOUND_RETRY_MAX_WORKERS"), "10"))
	if err != nil || workers < 1 || workers > 10 {
		return nil, errors.New("retry workers must be between 1 and 10")
	}
	delay, err := strconv.Atoi(util.FirstNonBlank(os.Getenv("OUTBOUND_RETRY_INITIAL_DELAY_MS"), "60000"))
	if err != nil || delay <= 0 {
		return nil, errors.New("retry delay must be positive")
	}
	return &OutboundRetryWorker{ctx, make(chan struct{}, workers), time.Duration(delay) * time.Millisecond}, nil
}

func (w *OutboundRetryWorker) Register(stream *changes.Changes, registry *jobs.NotificationRuleRegistry, collection, operation string, send, outcome Handler) (*OutboundRetryQueue, error) {
	c := registry.DB.Collection(collection)
	if _, err := c.Indexes().CreateMany(w.ctx, []mongo.IndexModel{
		{Keys: bson.D{{Key: "operation", Value: 1}, {Key: "status", Value: 1}, {Key: "nextAttemptAt", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("outbound_retry_due")},
		{Keys: bson.D{{Key: "operation", Value: 1}, {Key: "reportAt", Value: 1}, {Key: "_id", Value: 1}}, Options: options.Index().SetName("outbound_retry_report_due")},
	}); err != nil {
		return nil, err
	}
	q := &OutboundRetryQueue{collection: c, operation: operation, delay: w.delay}
	q.send = func(ctx context.Context, task *OutboundRetryTask) error {
		for _, run := range task.Jobs {
			rule, err := (jobs.JobRule{Registry: registry, Key: run.RuleKey, Group: run.GroupID}).Find(ctx)
			if err != nil {
				return err
			}
			if rule != nil && rule.Enabled != nil && *rule.Enabled {
				return send(ctx, task)
			}
		}
		if len(task.Jobs) != 0 {
			return Deferred(time.Minute)
		}
		return send(ctx, task)
	}
	q.report = func(ctx context.Context, task *OutboundRetryTask) error {
		if outcome != nil {
			if err := outcome(ctx, task); err != nil {
				return err
			}
		}
		detail := fmt.Sprintf("External delivery %s; attempt %d/3.", task.Status, task.AttemptCount)
		for _, run := range task.Jobs {
			if run.StartedAtISO == "" {
				continue
			}
			job := jobs.JobRule{Registry: registry, Key: run.RuleKey, Group: run.GroupID}
			if err := notifications.RecordRetryOutcome(ctx, job, run.StartedAtISO, task.AttemptCount, task.Status, detail); err != nil {
				return err
			}
		}
		return nil
	}
	stream.Watch(changes.Subscription{Name: "outbound-retry-" + collection, Collections: []string{collection}, Fields: []string{"status", "nextAttemptAt", "reportAt"}, Run: func(ctx context.Context) (time.Time, error) { return w.drain(ctx, q) }})
	return q, nil
}

func (w *OutboundRetryWorker) drain(ctx context.Context, q *OutboundRetryQueue) (time.Time, error) {
drain:
	for ctx.Err() == nil {
		// Reserve the slot before taking a durable attempt from the queue.
		select {
		case w.slots <- struct{}{}:
		default:
			break drain
		}
		task, err := q.claim(ctx, time.Now())
		if task == nil && err == nil {
			task, err = q.claimReport(ctx, time.Now(), "")
		}
		if err != nil || task == nil {
			<-w.slots
			if err != nil {
				return time.Time{}, err
			}
			break
		}
		go func() {
			defer func() { <-w.slots }()
			if err := q.execute(w.ctx, task); err != nil && w.ctx.Err() == nil {
				log.Printf("retry %s execution failed: %v", q.operation, err)
			}
		}()
	}
	due, err := q.nextDue(ctx)
	if due.IsZero() || err != nil {
		return due, err
	}
	if check := time.Now().Add(time.Second); due.Before(check) {
		due = check
	}
	return due, nil
}
