package service

import (
	"context"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/redis"
	"github.com/fssrepository/myscoutee-base/server/go/domain/administration/config"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"log"
	"maps"
	"os"
	"strconv"
	"sync/atomic"
	"time"
)

const telemetryRule = "admin-telemetry"

type telemetryCursor struct {
	offset          string
	pending         []redis.StreamRecord
	derived, queues uint64
	day             string
}
type telemetryWorker struct {
	registry        *jobs.NotificationRuleRegistry
	labels          *localization.Cache
	settings        config.Stats
	derived, queues atomic.Uint64
	cursors         map[string]*telemetryCursor
}

func WatchTelemetry(ctx context.Context, changeset *changes.Changes, registry *jobs.NotificationRuleRegistry, labels *localization.Cache) {
	settings := config.TelemetrySettings()
	if !settings.Enabled {
		return
	}
	worker := &telemetryWorker{registry: registry, labels: labels, settings: settings, cursors: map[string]*telemetryCursor{}}
	watch := func(name string, collections, fields []string, revision *atomic.Uint64) {
		dirty := func() { revision.Add(1) }
		changeset.Watch(changes.Subscription{Name: name, Collections: collections, Fields: fields, BeforeWakeup: dirty, Disconnect: dirty, Run: func(context.Context) (time.Time, error) { return time.Time{}, nil }})
	}
	// Other domains send their revisions through adminWorkerSignals.
	watch("admin-stat-inputs", []string{"users"}, nil, &worker.derived)
	watch("admin-derived-signals", []string{"adminWorkerSignals"}, []string{"derivedRevision"}, &worker.derived)
	watch("admin-queue-inputs", []string{"adminWorkerSignals"}, []string{"queuesRevision"}, &worker.queues)
	window := time.Minute
	if n, err := strconv.Atoi(os.Getenv("ADMIN_STATS_TELEMETRY_WINDOW_MS")); err == nil && n > 0 {
		window = time.Duration(n) * time.Millisecond
	}
	go worker.run(ctx, window)
}

func (w *telemetryWorker) run(ctx context.Context, window time.Duration) {
	unavailable := false
	for ctx.Err() == nil {
		err := w.drain(ctx)
		if err != nil && !unavailable {
			log.Printf("Admin telemetry pass failed, retrying: %v", err)
		}
		unavailable = err != nil
		deadline := time.Now().Add(window)
		for ctx.Err() == nil {
			remaining := time.Until(deadline)
			if remaining <= 0 {
				break
			}
			offsets := map[string]string{}
			for key, c := range w.cursors {
				if len(c.pending) == 0 {
					offsets[key] = c.offset
				}
			}
			if len(offsets) == 0 || remaining < time.Millisecond {
				select {
				case <-ctx.Done():
					return
				case <-time.After(remaining):
				}
				break
			}
			batches, err := w.registry.Redis.ReadPayloads(ctx, offsets, w.settings.MaxBatchSize, min(remaining, 30*time.Second))
			if err != nil {
				if !unavailable && ctx.Err() == nil {
					log.Print("Admin telemetry Redis reader unavailable, retrying")
				}
				unavailable = true
				select {
				case <-ctx.Done():
					return
				case <-time.After(min(time.Until(deadline), 5*time.Second)):
				}
				continue
			}
			for key, batch := range batches {
				if c := w.cursors[key]; c != nil {
					c.pending = batch
				}
			}
		}
	}
}
func (w *telemetryWorker) drain(ctx context.Context) error {
	rules, err := w.registry.ConfiguredGroups(ctx, telemetryRule)
	if err != nil {
		return err
	}
	active := make(map[string]bool, len(rules))
	var failed error
	for _, job := range rules {
		key := w.settings.Key(w.registry.Demo, job.Group)
		active[key] = true
		if err := w.pass(ctx, job, key); err != nil {
			failed = err
		}
	}
	maps.DeleteFunc(w.cursors, func(k string, _ *telemetryCursor) bool { return !active[k] })
	return failed
}
func (w *telemetryWorker) pass(ctx context.Context, job jobs.JobRule, key string) error {
	c := w.cursors[key]
	if c == nil {
		offset, err := initialOffset(ctx, w.registry.DB, snapshotKey(job.Group))
		if err != nil {
			return err
		}
		c = &telemetryCursor{offset: offset}
		w.cursors[key] = c
	}
	// Capture before reading so a concurrent write leaves work for the next window.
	derived, queues := w.derived.Load(), w.queues.Load()
	now := time.Now().UTC()
	day := now.Format(time.DateOnly)
	refresh := c.day != day || c.derived != derived
	if !refresh && c.queues == queues && len(c.pending) == 0 {
		return nil
	}
	selected, err := w.labels.Resolve(ctx, "en")
	if err != nil {
		return err
	}
	labels := selected.Bundle("en", "", "").Data
	run, err := job.Begin(ctx, jobs.ScheduledJob, labels["admin.jobs.run.detail.scheduled.started"], telemetryRule, now)
	if err != nil || run == nil {
		return err
	}
	if err := applyTelemetry(ctx, w.registry.DB, job.Group, c.pending, refresh, labels["stats.segment.community"]); err != nil {
		_, _ = run.Finish(ctx, 0, "failed", labels["admin.jobs.run.detail.telemetry.failed"])
		return err
	}
	if n := len(c.pending); n > 0 {
		ids := make([]string, n)
		for i, r := range c.pending {
			ids[i] = r.ID
		}
		if err := w.registry.Redis.DeleteRecords(ctx, key, ids); err != nil {
			_, _ = run.Finish(ctx, 0, "failed", labels["admin.jobs.run.detail.telemetry.failed"])
			return err
		}
		c.offset = ids[n-1]
		c.pending = nil
	}
	c.day = day
	c.derived = derived
	c.queues = queues
	_, err = run.Finish(ctx, 0, "completed", labels["admin.jobs.run.detail.scheduled.completed"])
	return err
}
