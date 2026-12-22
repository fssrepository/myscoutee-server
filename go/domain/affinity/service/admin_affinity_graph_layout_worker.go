package service

import (
	"context"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"log"
	"os"
	"strconv"
	"strings"
	"time"
)

const layoutRule = "affinity-graph-layout"

func StartGraphLayout(ctx context.Context, registry *jobs.NotificationRuleRegistry, labels *localization.Cache) {
	delay := 5 * time.Second
	if n, err := strconv.Atoi(os.Getenv("ADMIN_AFFINITY_GRAPH_LAYOUT_WORKER_CHECK_DELAY_MS")); err == nil && n > 0 {
		delay = time.Duration(n) * time.Millisecond
	}
	go func() {
		for ctx.Err() == nil {
			rules, err := registry.ConfiguredGroups(ctx, layoutRule)
			if err != nil {
				log.Print("Could not read affinity graph layout rules")
			}
			for _, job := range rules {
				if err := runLayout(ctx, job, labels); err != nil {
					log.Print("Affinity graph layout job failed")
				}
			}
			select {
			case <-ctx.Done():
				return
			case <-time.After(delay):
			}
		}
	}()
}
func runLayout(ctx context.Context, job jobs.JobRule, labels *localization.Cache) error {
	selected, err := labels.Resolve(ctx, "en")
	if err != nil {
		return err
	}
	messages := selected.Bundle("en", "", "").Data
	run, err := job.Begin(ctx, jobs.ScheduledJob, messages["admin.jobs.run.detail.graph.layout.started"], layoutRule, time.Now().UTC())
	if err != nil || run == nil {
		return err
	}
	m, err := RebuildGraph(ctx, job.Registry.DB, job.Group)
	if err != nil {
		_, _ = run.Finish(ctx, 0, "failed", messages["admin.jobs.run.detail.graph.layout.failed"])
		return err
	}
	detail := strings.NewReplacer("{members}", strconv.Itoa(m.MemberCount), "{links}", strconv.Itoa(m.LinkCount)).Replace(messages["admin.jobs.run.detail.graph.layout.completed"])
	_, err = run.Finish(ctx, m.LinkCount, "completed", detail)
	return err
}
