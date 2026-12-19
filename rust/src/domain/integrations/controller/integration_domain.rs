use super::integration_read::community_actor;
use crate::domain::{
    campaigns::service::campaigns,
    community::{
        controller::publish_case,
        dto::case_details::Command as CaseCommand,
        service::{
            community_announcements as announcements, community_case_actions,
            community_case_save::{self, Change, SaveCase},
            community_scheduled_tasks as tasks, service_offerings as offerings,
        },
    },
    groups::api::base_groups::BASE_IDS,
};
use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{post, put},
};
use myscoutee_base::domain::integrations::{
    config::integration_token_authentication_filter::Client, controller::Api,
};
use serde::Deserialize;
use serde_json::{Value, json};
type Response = Result<Json<Value>, StatusCode>;
type Body<T> = Result<Json<T>, JsonRejection>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const PUBLICATION: [&str; 4] = ["publish", "unpublish", "trash", "restore"];

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/integrations/v1/campaigns/{id}", put(update_campaign))
        .route(
            "/integrations/v1/campaigns/{id}/action",
            post(campaign_action),
        )
        .route("/integrations/v1/cases", post(save_case))
        .route("/integrations/v1/cases/{id}/action", post(case_action))
        .route("/integrations/v1/announcements", post(save_announcement))
        .route(
            "/integrations/v1/announcements/{id}/action",
            post(announcement_action),
        )
        .route("/integrations/v1/scheduled-tasks", post(save_task))
        .route(
            "/integrations/v1/scheduled-tasks/{id}/action",
            post(task_action),
        )
        .route(
            "/integrations/v1/services/{id}/action",
            post(service_action),
        )
}
fn receipt(row: &Value) -> Json<Value> {
    Json(json!({"id":row["id"],"status":row["status"],"version":row["version"]}))
}
#[derive(Deserialize)]
struct Action {
    action: String,
}
async fn update_campaign(
    c: Client,
    Path(id): Path<String>,
    req: Body<campaigns::Save>,
) -> Response {
    if c.admin || c.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let viewer = campaigns::actor(&c.db, &c.profile).await?;
    let Json(mut q) = req.map_err(|_| BAD)?;
    q.id = Some(id);
    Ok(receipt(&campaigns::save(&c.db, &viewer, q).await?))
}
async fn campaign_action(c: Client, Path(id): Path<String>, req: Body<Action>) -> Response {
    if c.admin || c.operator {
        return Err(StatusCode::FORBIDDEN);
    }
    let viewer = campaigns::actor(&c.db, &c.profile).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    if !PUBLICATION.contains(&q.action.as_str()) {
        return Err(BAD);
    }
    Ok(receipt(
        &campaigns::action(&c.db, &viewer, &id, &q.action).await?,
    ))
}
async fn changed(api: &Api, c: &Client, actor: &str, change: Change) -> Response {
    publish_case(&api.chats(c), api.outbox(c), actor, &change, None).await?;
    Ok(Json(
        json!({"id":change.id(),"status":change.record.get("status"),"version":change.record.get("version")}),
    ))
}
async fn save_case(State(api): State<Api>, c: Client, req: Body<SaveCase>) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    let change = community_case_save::save(&c.db, actor, q).await?;
    changed(&api, &c, actor, change).await
}
async fn case_action(
    State(api): State<Api>,
    c: Client,
    Path(id): Path<String>,
    req: Body<CaseCommand>,
) -> Response {
    let actor = community_actor(&c).await?;
    let Json(cmd) = req.map_err(|_| BAD)?;
    if !matches!(
        cmd.action.as_str(),
        "invite-members"
            | "remove-member"
            | "invite-chat"
            | "save-board-task"
            | "delete-board-task"
            | "start"
            | "complete"
            | "cancel"
            | "trash"
            | "reopen"
            | "invite-provider"
    ) {
        return Err(BAD);
    }
    let command = CaseCommand {
        action: cmd.action,
        version: cmd.version,
        member_account_ids: cmd.member_account_ids,
        provider_account_id: cmd.provider_account_id,
        service_id: cmd.service_id,
        task: cmd.task,
        task_id: cmd.task_id,
        offer_id: None,
        amount: None,
        currency: None,
        note: None,
        work_policy: None,
        refund_policy: None,
        work_policies: None,
        refund_policies: None,
    };
    let change = community_case_actions::apply(&c.db, actor, &id, command).await?;
    changed(&api, &c, actor, change).await
}
async fn save_announcement(
    State(api): State<Api>,
    c: Client,
    req: Body<announcements::Save>,
) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    let mut outbox = api.outbox(&c);
    outbox.group = Some(BASE_IDS[1]);
    Ok(receipt(
        &announcements::save(&c.db, actor, &c.identity.owner_user_id, q, &outbox).await?,
    ))
}
async fn announcement_action(
    State(api): State<Api>,
    c: Client,
    Path(id): Path<String>,
    req: Body<Action>,
) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    if q.action != "close" && !PUBLICATION.contains(&q.action.as_str()) {
        return Err(BAD);
    }
    let mut outbox = api.outbox(&c);
    outbox.group = Some(BASE_IDS[1]);
    let cmd = announcements::Command {
        action: q.action,
        choice: None,
    };
    Ok(receipt(
        &announcements::action(&c.db, actor, &id, cmd, &outbox).await?,
    ))
}
async fn save_task(c: Client, req: Body<tasks::SaveTask>) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    Ok(receipt(&tasks::save(&c.db, actor, q).await?))
}
async fn task_action(c: Client, Path(id): Path<String>, req: Body<Action>) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    if !matches!(q.action.as_str(), "pause" | "resume" | "trash" | "restore") {
        return Err(BAD);
    }
    Ok(receipt(&tasks::action(&c.db, actor, &id, &q.action).await?))
}
async fn service_action(c: Client, Path(id): Path<String>, req: Body<Action>) -> Response {
    let actor = community_actor(&c).await?;
    let Json(q) = req.map_err(|_| BAD)?;
    if !PUBLICATION.contains(&q.action.as_str()) {
        return Err(BAD);
    }
    Ok(receipt(
        &offerings::action(&c.db, actor, &id, &q.action).await?["service"],
    ))
}
