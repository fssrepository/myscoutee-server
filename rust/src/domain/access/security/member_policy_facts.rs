use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::{
    common::sortable_date,
    domain::{
        accounts::profile_strings,
        chat::mapper::chat::{nullable, text},
    },
};

async fn workspace_event(db: &Database, id: &str, workspace: &str) -> Result<Option<Document>> {
    let mut rows = db
        .collection::<Document>("events")
        .find(doc! {"sourceId":id,"workspaceGroupId":nullable(workspace)})
        .projection(doc! {"updatedDate":1,"creatorUserId":1,"admins":1,"status":1})
        .await?;
    let mut preferred = None;
    let mut stamp = i64::MIN;
    while let Some(row) = rows.try_next().await? {
        let n = sortable_date(text(&row, "updatedDate"));
        if n >= stamp {
            stamp = n;
            preferred = Some(row);
        }
    }
    Ok(preferred)
}

pub async fn can_manage_members(
    db: &Database,
    kind: &str,
    id: &str,
    actor: &str,
    workspace: &str,
) -> Result<bool> {
    if id.is_empty() || actor.is_empty() {
        return Ok(false);
    }
    if kind == "event" {
        let preferred = workspace_event(db, id, workspace).await?;
        if preferred.is_some_and(|row| {
            text(&row, "creatorUserId") == actor
                || profile_strings(&row, "admins").iter().any(|a| a == actor)
        }) {
            return Ok(true);
        }
    }
    let row = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":kind,"ownerId":id,"userId":actor})
        .await?;
    Ok(row.is_some_and(|u| {
        text(&u, "status").eq_ignore_ascii_case("accepted")
            && (text(&u, "role") == "Admin" || (kind != "event" && text(&u, "role") == "Manager"))
    }))
}

pub async fn can_manage_event(db: &Database, id: &str, user: &Document) -> Result<bool> {
    Ok(event_member_facts(db, id, user).await?.0)
}

pub(crate) async fn participation(
    db: &Database,
    kind: &str,
    id: &str,
    uid: &str,
) -> Result<(bool, String)> {
    let member = db
        .collection::<Document>("activityMembers")
        .find_one(doc! {"ownerType":kind,"ownerId":id,"userId":uid})
        .projection(doc! {"status":1,"role":1})
        .await?
        .unwrap_or_default();
    let accepted = matches!(
        text(&member, "status").to_ascii_lowercase().as_str(),
        "a" | "accepted"
    );
    Ok((accepted, text(&member, "role").into()))
}

async fn event_member_facts(
    db: &Database,
    id: &str,
    user: &Document,
) -> Result<(bool, bool, bool)> {
    let actor = text(user, "userId");
    if actor.is_empty() || id.is_empty() {
        return Ok((false, false, false));
    }
    let (accepted, role) = participation(db, "event", id, actor).await?;
    let active = !matches!(
        text(user, "status").to_ascii_uppercase().as_str(),
        "B" | "D" | "I"
    ) && !matches!(
        text(user, "profileStatus"),
        "inactive" | "blocked" | "deleted"
    );
    if !active {
        return Ok((false, accepted, false));
    }
    let Some(e) = workspace_event(db, id, text(user, "workspaceGroupId")).await? else {
        return Ok((false, accepted, false));
    };
    let owner = text(&e, "creatorUserId") == actor
        || profile_strings(&e, "admins").iter().any(|a| a == actor);
    let manager = accepted && role == "Manager";
    let manage = owner || manager || accepted && role == "Admin";
    let takeover = text(&e, "status") == "UR" && (owner || manager);
    Ok((manage, accepted, takeover))
}

pub async fn event_member_allowed(
    db: &Database,
    key: &str,
    id: &str,
    user: &Document,
) -> Result<bool> {
    let actor = text(user, "userId");
    if actor.is_empty() || id.is_empty() {
        return Ok(false);
    }
    let (manage, accepted, takeover) = event_member_facts(db, id, user).await?;
    myscoutee_base::domain::access::access_control::allows(
        db,
        key,
        actor,
        actor,
        id,
        &[
            ("actorCanManageEvent", manage),
            ("actorCanTakeOverEvent", takeover),
            ("acceptedParticipation", accepted),
        ],
    )
    .await
}

pub async fn can_apply_event_member_action(
    db: &Database,
    policy_key: &str,
    event: &Document,
    actor: &str,
    target: &str,
    current: &Document,
) -> Result<bool> {
    let id = text(event, "sourceId");
    let manager =
        can_manage_members(db, "event", id, actor, text(event, "workspaceGroupId")).await?;
    let protected = text(event, "creatorUserId") == target
        || text(current, "status") == "accepted" && text(current, "role") == "Admin";
    myscoutee_base::domain::access::access_control::allows(
        db,
        policy_key,
        actor,
        target,
        id,
        &[
            ("actorCanManageMembers", manager),
            ("subjectIsNotProtectedMember", !protected),
            ("pendingParticipation", text(current, "status") == "pending"),
            (
                "acceptedParticipation",
                text(current, "status") == "accepted",
            ),
            (
                "disqualifiedParticipation",
                text(current, "status") == "disqualified",
            ),
        ],
    )
    .await
}
