use axum::http::StatusCode;
use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::mongo_id,
    domain::{
        access::access_control::allows, chat::mapper::chat::text,
        integrations::service::integration_capabilities::PERSONAL_READ_OPERATIONS,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct GroupScope {
    #[serde(rename = "_id", with = "mongo_id")]
    id: String,
    name: Option<String>,
}

pub fn describe<'a>(
    db: &'a Database,
    profile: &'a Document,
    read: bool,
) -> BoxFuture<'a, Result<(Vec<&'static str>, Vec<Value>), StatusCode>> {
    Box::pin(async move {
        let failed = |_| StatusCode::SERVICE_UNAVAILABLE;
        let id = text(profile, "userId");
        let account = match text(profile, "accountUserId") {
            "" => id,
            v => v,
        };
        let group = text(profile, "workspaceGroupId");
        let personal = group.is_empty();
        let kind = group_kind(db, group).await?;
        let ids = db
            .collection::<Document>("activityMembers")
            .distinct(
                "ownerId",
                doc! {"ownerType":"community","userId":account,"status":"accepted","role":"Admin"},
            )
            .await
            .map_err(failed)?;
        let keys: Vec<_> = ids
            .iter()
            .filter_map(|v| v.as_str().map(mongo_id::value))
            .collect();
        let mut invites = Vec::new();
        if !keys.is_empty() {
            let mut rows: Vec<GroupScope> = db
                .collection::<GroupScope>("communityGroups")
                .find(doc! {"_id":{"$in":keys}})
                .projection(doc! {"name":1})
                .await
                .map_err(failed)?
                .try_collect()
                .await
                .map_err(failed)?;
            rows.sort_by(|a, b| a.id.cmp(&b.id));
            invites.extend(
                rows.into_iter()
                    .map(|row| json!({"id":row.id,"name":row.name})),
            );
        }
        let event = allows(db, "event.create", id, id, "*", &[])
            .await
            .map_err(failed)?;
        let asset = personal
            && allows(db, "asset.create", account, id, "*", &[])
                .await
                .map_err(failed)?;
        Ok((
            operations(&kind, personal, !invites.is_empty(), event, asset, read),
            invites,
        ))
    })
}

fn operations(
    kind: &str,
    personal: bool,
    invite: bool,
    event: bool,
    asset: bool,
    read: bool,
) -> Vec<&'static str> {
    let mut ops = vec!["event", "encounters", "inviteParticipants"];
    if event {
        ops.push("createEvents")
    }
    if asset && personal {
        ops.push("createAssets")
    }
    match kind {
        "work" => ops.extend(["createCampaigns", "updateCampaign", "campaignAction"]),
        "community" => ops.extend([
            "saveCase",
            "caseAction",
            "saveAnnouncement",
            "announcementAction",
            "saveScheduledTask",
            "scheduledTaskAction",
            "serviceAction",
        ]),
        _ => {}
    }
    if invite {
        ops.push("inviteGroupParticipants")
    }
    if read {
        ops.extend(["listEvents", "eventDetails", "listGroups", "groupDetails"]);
        ops.extend(PERSONAL_READ_OPERATIONS);
        ops.push("listRatings");
        if personal {
            ops.extend(["listAssets", "assetDetails"])
        }
        match kind {
            "work" => ops.extend(["listCampaigns", "campaignDetails", "campaignHistory"]),
            "community" => ops.extend([
                "listServices",
                "serviceDetails",
                "listCases",
                "caseDetails",
                "listAnnouncements",
                "announcementDetails",
                "listScheduledTasks",
            ]),
            _ => {}
        }
    }
    ops
}

pub async fn group_kind(db: &Database, group: &str) -> Result<String, StatusCode> {
    let space = if group.is_empty() {
        Document::new()
    } else {
        db.collection::<Document>("communityGroups")
            .find_one(doc! {"_id":mongo_id::value(group)})
            .projection(doc! {"groupType":1})
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .ok_or(StatusCode::FORBIDDEN)?
    };
    Ok(text(&space, "groupType").to_owned())
}
