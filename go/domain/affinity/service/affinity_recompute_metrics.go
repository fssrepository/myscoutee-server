package service

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"sync"
	"sync/atomic"
	"time"
)

type metricValues struct {
	scheduledPasses              int64
	wakeupPasses                 int64
	emptyPasses                  int64
	busySkips                    int64
	taskReadCount                int64
	taskReadMs                   int64
	tasksDue                     int64
	tasksLeased                  int64
	dueToRunningSamples          int64
	dueToRunningMs               int64
	enqueueToRunningSamples      int64
	enqueueToRunningMs           int64
	recomputeRuntimeSamples      int64
	recomputeRuntimeMs           int64
	changeStreamEvents           int64
	changeStreamIgnoredEvents    int64
	changeStreamImmediateWakeups int64
	changeStreamTimerWakeups     int64
	changeStreamFutureTimers     int64
	changeStreamErrors           int64
}

type recomputeMetrics struct {
	sync.Mutex
	running atomic.Bool
	values  metricValues
	timer   time.Time
}
type metricsKey struct {
	demo  bool
	group string
}

var counters sync.Map

func recomputeCounters(demo bool, group *string) *recomputeMetrics {
	key := metricsKey{demo: demo}
	if group != nil {
		key.group = *group
	}
	if m, ok := counters.Load(key); ok {
		return m.(*recomputeMetrics)
	}
	m, _ := counters.LoadOrStore(key, &recomputeMetrics{})
	return m.(*recomputeMetrics)
}
func RecomputeMetrics(demo bool, group *string) bson.M {
	m := recomputeCounters(demo, group)
	m.Lock()
	v := m.values
	m.Unlock()
	return bson.M{
		"scheduledPasses":              v.scheduledPasses,
		"wakeupPasses":                 v.wakeupPasses,
		"emptyPasses":                  v.emptyPasses,
		"busySkips":                    v.busySkips,
		"taskReadCount":                v.taskReadCount,
		"avgTaskReadMs":                v.taskReadMs / max(1, v.taskReadCount),
		"tasksDue":                     v.tasksDue,
		"tasksLeased":                  v.tasksLeased,
		"dueToRunningSamples":          v.dueToRunningSamples,
		"avgDueToRunningMs":            v.dueToRunningMs / max(1, v.dueToRunningSamples),
		"enqueueToRunningSamples":      v.enqueueToRunningSamples,
		"avgEnqueueToRunningMs":        v.enqueueToRunningMs / max(1, v.enqueueToRunningSamples),
		"recomputeRuntimeSamples":      v.recomputeRuntimeSamples,
		"avgRecomputeRuntimeMs":        v.recomputeRuntimeMs / max(1, v.recomputeRuntimeSamples),
		"changeStreamEvents":           v.changeStreamEvents,
		"changeStreamIgnoredEvents":    v.changeStreamIgnoredEvents,
		"changeStreamImmediateWakeups": v.changeStreamImmediateWakeups,
		"changeStreamTimerWakeups":     v.changeStreamTimerWakeups,
		"changeStreamFutureTimers":     v.changeStreamFutureTimers,
		"changeStreamErrors":           v.changeStreamErrors,
	}
}
func (m *recomputeMetrics) wakeup(due, now time.Time, changed bool) {
	m.Lock()
	defer m.Unlock()
	if changed {
		m.values.changeStreamEvents++
	}
	if !due.IsZero() && due.After(now) {
		if !m.timer.Equal(due) {
			m.timer = due
			m.values.changeStreamFutureTimers++
		} else if changed {
			m.values.changeStreamIgnoredEvents++
		}
	} else if due.IsZero() {
		if changed {
			m.values.changeStreamIgnoredEvents++
		}
		m.timer = time.Time{}
	} else if !m.timer.IsZero() && !m.timer.After(now) {
		m.values.changeStreamTimerWakeups++
		m.timer = time.Time{}
	} else {
		m.values.changeStreamImmediateWakeups++
		m.timer = time.Time{}
	}
}
func (m *recomputeMetrics) record(scheduled bool, read, runtime time.Duration, n int, leased []bson.M, now time.Time) {
	m.Lock()
	defer m.Unlock()
	if scheduled {
		m.values.scheduledPasses++
	} else {
		m.values.wakeupPasses++
	}
	if len(leased) == 0 {
		m.values.emptyPasses++
	}
	m.values.taskReadCount++
	m.values.taskReadMs += read.Milliseconds()
	m.values.tasksDue += int64(n)
	m.values.tasksLeased += int64(len(leased))
	for _, t := range leased {
		for i, k := range []string{"availableAtIso", "updatedDate"} {
			s := field(t, k)
			if i == 1 && s == "" {
				s = field(t, "createdDate")
			}
			if at, err := time.Parse(time.RFC3339Nano, s); err == nil {
				d := max(0, now.Sub(at).Milliseconds())
				if i == 0 {
					m.values.dueToRunningSamples++
					m.values.dueToRunningMs += d
				} else {
					m.values.enqueueToRunningSamples++
					m.values.enqueueToRunningMs += d
				}
			}
		}
	}
	m.values.recomputeRuntimeSamples++
	m.values.recomputeRuntimeMs += runtime.Milliseconds()
}
