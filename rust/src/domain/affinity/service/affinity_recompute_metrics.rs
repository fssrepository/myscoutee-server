use super::absolute_affinity::text;
use mongodb::bson::Document;
use myscoutee_base::common::parse_exact_instant;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use time::OffsetDateTime;
#[derive(Default, Copy, Clone)]
pub(super) struct Values {
    pub scheduled_passes: i64,
    pub wakeup_passes: i64,
    pub empty_passes: i64,
    pub busy_skips: i64,
    pub task_read_count: i64,
    pub task_read_ms: i64,
    pub tasks_due: i64,
    pub tasks_leased: i64,
    pub due_to_running_samples: i64,
    pub due_to_running_ms: i64,
    pub enqueue_to_running_samples: i64,
    pub enqueue_to_running_ms: i64,
    pub recompute_runtime_samples: i64,
    pub recompute_runtime_ms: i64,
    pub change_stream_events: i64,
    pub change_stream_ignored_events: i64,
    pub change_stream_immediate_wakeups: i64,
    pub change_stream_timer_wakeups: i64,
    pub change_stream_future_timers: i64,
    pub change_stream_errors: i64,
}
#[derive(Default)]
pub(super) struct Metrics {
    pub running: Arc<tokio::sync::Mutex<()>>,
    pub values: Values,
    timer: Option<OffsetDateTime>,
}
type Counters = HashMap<(bool, String), Arc<Mutex<Metrics>>>;
static COUNTERS: LazyLock<Mutex<Counters>> = LazyLock::new(Default::default);
pub(super) fn counters(demo: bool, group: Option<&str>) -> Arc<Mutex<Metrics>> {
    COUNTERS
        .lock()
        .unwrap()
        .entry((demo, group.unwrap_or_default().into()))
        .or_default()
        .clone()
}
pub fn snapshot(demo: bool, group: Option<&str>) -> Value {
    let v = counters(demo, group).lock().unwrap().values;
    json!({
        "scheduledPasses": v.scheduled_passes,
        "wakeupPasses": v.wakeup_passes,
        "emptyPasses": v.empty_passes,
        "busySkips": v.busy_skips,
        "taskReadCount": v.task_read_count,
        "avgTaskReadMs": v.task_read_ms / v.task_read_count.max(1),
        "tasksDue": v.tasks_due,
        "tasksLeased": v.tasks_leased,
        "dueToRunningSamples": v.due_to_running_samples,
        "avgDueToRunningMs": v.due_to_running_ms / v.due_to_running_samples.max(1),
        "enqueueToRunningSamples": v.enqueue_to_running_samples,
        "avgEnqueueToRunningMs": v.enqueue_to_running_ms / v.enqueue_to_running_samples.max(1),
        "recomputeRuntimeSamples": v.recompute_runtime_samples,
        "avgRecomputeRuntimeMs": v.recompute_runtime_ms / v.recompute_runtime_samples.max(1),
        "changeStreamEvents": v.change_stream_events,
        "changeStreamIgnoredEvents": v.change_stream_ignored_events,
        "changeStreamImmediateWakeups": v.change_stream_immediate_wakeups,
        "changeStreamTimerWakeups": v.change_stream_timer_wakeups,
        "changeStreamFutureTimers": v.change_stream_future_timers,
        "changeStreamErrors": v.change_stream_errors,
    })
}
impl Metrics {
    pub fn wakeup(&mut self, due: Option<OffsetDateTime>, now: OffsetDateTime, changed: bool) {
        self.values.change_stream_events += i64::from(changed);
        match due {
            None => {
                self.values.change_stream_ignored_events += i64::from(changed);
                self.timer = None;
            }
            Some(at) if at > now => {
                if self.timer != due {
                    self.timer = due;
                    self.values.change_stream_future_timers += 1
                } else {
                    self.values.change_stream_ignored_events += i64::from(changed)
                }
            }
            _ => {
                if self.timer.is_some_and(|at| at <= now) {
                    self.values.change_stream_timer_wakeups += 1
                } else {
                    self.values.change_stream_immediate_wakeups += 1
                }
                self.timer = None;
            }
        }
    }
    pub fn record(
        &mut self,
        scheduled: bool,
        read: Duration,
        runtime: Duration,
        n: usize,
        leased: &[Document],
        now: OffsetDateTime,
    ) {
        let v = &mut self.values;
        if scheduled {
            v.scheduled_passes += 1
        } else {
            v.wakeup_passes += 1
        }
        v.empty_passes += i64::from(leased.is_empty());
        v.task_read_count += 1;
        v.task_read_ms += read.as_millis() as i64;
        v.tasks_due += n as i64;
        v.tasks_leased += leased.len() as i64;
        for t in leased {
            for (i, k) in ["availableAtIso", "updatedDate"].into_iter().enumerate() {
                let mut s = text(t, k);
                if i == 1 && s.is_empty() {
                    s = text(t, "createdDate")
                }
                if let Some(at) = parse_exact_instant(s) {
                    let d = (now - at).whole_milliseconds().max(0) as i64;
                    if i == 0 {
                        v.due_to_running_samples += 1;
                        v.due_to_running_ms += d
                    } else {
                        v.enqueue_to_running_samples += 1;
                        v.enqueue_to_running_ms += d
                    }
                }
            }
        }
        v.recompute_runtime_samples += 1;
        v.recompute_runtime_ms += runtime.as_millis() as i64;
    }
}
