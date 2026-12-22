use crate::domain::{
    administration::service::administrative_actor,
    notifications::service::admin_notification::AdminNotifications,
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use myscoutee_base::domain::{
    accounts::{AccountLogin, auth::Authenticated, query},
    notifications::{
        NotificationRuleConfig, service::notification_rule_registry::NotificationRuleRegistry,
    },
};
use std::sync::Arc;

type Registries = Vec<Arc<NotificationRuleRegistry>>;

use crate::domain::{events::service::event_scheduler, payments::service::exchange_rate_job};
use myscoutee_base::{
    common::iso,
    domain::{
        chat::controller::chats::ChatState,
        localization::{Cache, Catalog},
        media::{DELETION_JOB, DeletionQueue, service::MediaDeletionWorker},
        notifications::service::notification_rule_registry::{JobAdmission, JobRule, JobRun},
    },
};
use serde_json::{Value, json};
use time::OffsetDateTime;

struct ManualWorkers {
    deletions: Vec<MediaDeletionWorker>,
    chats: ChatState,
    labels: [Cache; 2],
}

pub fn routes(
    login: Arc<AccountLogin>,
    registries: &Registries,
    deletions: Vec<MediaDeletionWorker>,
    chats: ChatState,
    labels: [Cache; 2],
) -> Router {
    Router::new()
        .route("/admin/notifications", get(read).post(save))
        .route("/admin/notifications/{ruleKey}/runtime", get(read))
        .route(
            "/admin/notifications/{ruleKey}/run",
            axum::routing::post(run).layer(Extension(Arc::new(ManualWorkers {
                deletions,
                chats,
                labels,
            }))),
        )
        .layer(Extension(registries.clone()))
        .with_state(login)
}

async fn resolve(
    login: &AccountLogin,
    a: &Authenticated,
    registries: Registries,
    selected: &str,
) -> Result<(AdminNotifications, String), StatusCode> {
    let actor = administrative_actor::resolve(login, a, selected).await?;
    let registry = registries
        .into_iter()
        .find(|r| login.databases.shared || r.demo == a.demo)
        .ok_or(StatusCode::FORBIDDEN)?;
    let center = AdminNotifications {
        registry,
        group: actor.group,
    };
    Ok((center, actor.user.id))
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SaveRequest {
    admin_user_id: Option<String>,
    rules: Option<Vec<Option<NotificationRuleConfig>>>,
}

async fn save(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(registries): Extension<Registries>,
    uri: Uri,
    body: Bytes,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let input = if body.is_empty() {
        SaveRequest::default()
    } else {
        serde_json::from_slice::<Option<SaveRequest>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let (center, actor) = resolve(
        &login,
        &a,
        registries,
        input.admin_user_id.as_deref().unwrap_or_default(),
    )
    .await?;
    let rules = input
        .rules
        .unwrap_or_default()
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    let filter = query(&uri, "filter").unwrap_or_default();
    center
        .save(&login.databases.redis, &actor, &filter, rules)
        .await
        .map(Json)
}

async fn read(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(registries): Extension<Registries>,
    uri: Uri,
    key: Option<Path<String>>,
) -> Result<Response, StatusCode> {
    let selected = query(&uri, "adminUserId").unwrap_or_default();
    let (center, _) = resolve(&login, &a, registries, &selected).await?;
    let data = if let Some(Path(key)) = key {
        center.runtime(&key).await
    } else {
        let filter = query(&uri, "filter").unwrap_or_default();
        center.state(&filter).await.map(Some)
    }
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(match data {
        Some(value) => Json(value).into_response(),
        None => StatusCode::OK.into_response(),
    })
}

fn detail(catalog: &Catalog, suffix: &str) -> String {
    let key = format!("admin.jobs.run.detail.{suffix}");
    catalog
        .message("en", &key)
        .map(str::to_owned)
        .unwrap_or(key)
}

async fn run(
    State(login): State<Arc<AccountLogin>>,
    a: Authenticated,
    Extension(registries): Extension<Registries>,
    Extension(workers): Extension<Arc<ManualWorkers>>,
    Path(key): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let input = if body.is_empty() {
        SaveRequest::default()
    } else {
        serde_json::from_slice::<Option<SaveRequest>>(&body)
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or_default()
    };
    let (center, actor) = resolve(
        &login,
        &a,
        registries,
        input.admin_user_id.as_deref().unwrap_or_default(),
    )
    .await?;
    let key = key.trim();
    let job = JobRule {
        key: key.into(),
        registry: center.registry,
        group: center.group,
    };
    let catalog = workers.labels[usize::from(a.demo)]
        .messages("en")
        .await
        .snapshot();
    let message = |k: &str| detail(&catalog, k);
    let response = |label: &str, status: &str, text: String, at: String| {
        Json(
            json!({"ruleKey":key,"label":label,"affectedCount":0,"status":status,"detail":text,"ranAtIso":at}),
        )
    };
    let skipped = |label: &str, reason: &str| {
        response(
            label,
            "skipped",
            message(reason),
            iso(OffsetDateTime::now_utc()),
        )
    };
    let failure = StatusCode::SERVICE_UNAVAILABLE;
    let Some(rule) = job.find().await.map_err(|_| failure)? else {
        return Ok(skipped(key, "rule.not.found"));
    };
    let label = rule.label.trim();
    if rule.manual_run_enabled != Some(true) {
        return Ok(skipped(label, "manual.disabled"));
    }
    if rule.enabled != Some(true) {
        return Ok(skipped(label, "manual.suspended"));
    }
    let Some(run) = job
        .begin(
            JobAdmission::Manual,
            &message("manual.requested"),
            &actor,
            OffsetDateTime::now_utc(),
        )
        .await
        .map_err(|_| failure)?
    else {
        return Ok(skipped(label, "manual.busy"));
    };
    let started = iso(run.started);
    let text = match key {
        DELETION_JOB => "media.deletion.started".into(),
        exchange_rate_job::RULE => message("exchange.started"),
        event_scheduler::RANDOM_RULE => message("matched.started"),
        _ => {
            let text = message("action.no.manual.worker");
            let saved = run.finish(0, "skipped", &text).await.map_err(|_| failure)?;
            let at = saved
                .and_then(|v| v.run_state)
                .map(|s| s.last_run_at_iso)
                .unwrap_or_else(|| iso(OffsetDateTime::now_utc()));
            return Ok(response(label, "skipped", text, at));
        }
    };
    tokio::spawn(async move {
        if workers.execute(&login, &run, &catalog).await.is_err() {
            eprintln!("Manual notification job {} failed", run.job.key);
        }
    });
    Ok(response(label, "running", text, started))
}

impl ManualWorkers {
    async fn execute(
        &self,
        login: &AccountLogin,
        run: &JobRun,
        catalog: &Catalog,
    ) -> Result<(), myscoutee_base::common::bootstrap::Error> {
        let registry = &run.job.registry;
        let mut outbox = login.roles(registry.demo).outbox;
        outbox.group = run.job.group.as_deref();
        match run.job.key.as_str() {
            DELETION_JOB => {
                if let Some(mut worker) = self
                    .deletions
                    .iter()
                    .find(|w| Arc::ptr_eq(&w.registry, registry))
                    .cloned()
                {
                    worker.group = run.job.group.clone();
                    worker.run(&run.actor, run.started).await?;
                } else {
                    run.finish(0, "failed", "media.deletion.failed").await?;
                }
            }
            exchange_rate_job::RULE => {
                exchange_rate_job::refresh_exchange_rates(&outbox, run).await?
            }
            event_scheduler::RANDOM_RULE => {
                let profile = mongodb::bson::Document::new();
                let chats = self.chats.clone().for_profile(
                    &registry.db,
                    &login.databases.redis,
                    registry.demo,
                    &profile,
                );
                let result = async {
                    run.claim_pending().await?;
                    run.progress(1, &detail(catalog, "loading.published"))
                        .await?;
                    event_scheduler::assign_random_groups(&outbox, run, &chats).await
                }
                .await;
                match result {
                    Ok((plans, users)) => {
                        let result = detail(catalog, "generated")
                            .replace("{plans}", &plans.to_string())
                            .replace("{users}", &users.to_string());
                        run.finish(users as i32, "completed", &result).await?;
                    }
                    Err(err) => {
                        let restored = run.restore_pending("admin.jobs.table.users").await;
                        run.finish(0, "failed", &detail(catalog, "matched.failed"))
                            .await?;
                        restored?;
                        return Err(err.into());
                    }
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
