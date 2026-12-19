use super::super::{
    dto::navigator_contacts_dtos::{
        ContactChatAccess, ContactChatAccessSnapshot, NavigatorContact as Contact,
    },
    repository::navigator_contacts as repo,
};
use super::{
    home_user_profile::{game_card, text},
    impressions::impressions,
    user_experience_profiles::experiences,
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::{
    common::{bootstrap::Error, iso},
    domain::{
        accounts::{FriendshipReads, count, service::friendship_facts::FriendshipFacts},
        chat::Permissions,
    },
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;
use uuid::Uuid;

fn name(value: &str) -> String {
    if value.trim().is_empty() {
        "Contact"
    } else {
        value.trim()
    }
    .into()
}
fn gender(value: &str) -> String {
    if value.trim() == "woman" {
        "woman"
    } else {
        "man"
    }
    .into()
}

fn normalize(rows: Vec<Contact>, now: &str) -> Vec<Contact> {
    let mut result = Vec::with_capacity(rows.len());
    let mut index = HashMap::<String, usize>::new();
    for mut c in rows {
        c.id = c.id.trim().to_owned();
        c.user_id = c.user_id.trim().to_owned();
        if !now.is_empty() && c.id.is_empty() {
            if c.user_id.is_empty() {
                continue;
            }
            c.id = c.user_id.clone();
        }
        c.name = name(&c.name);
        c.gender = gender(&c.gender);
        for v in [
            &mut c.initials,
            &mut c.city,
            &mut c.avatar_url,
            &mut c.headline,
        ] {
            *v = v.trim().to_owned();
        }
        for v in [&mut c.created_at_iso, &mut c.updated_at_iso] {
            *v = if v.trim().is_empty() { now } else { v.trim() }.into();
        }
        c.methods.retain_mut(|m| {
            m.value = m.value.trim().into();
            if m.value.is_empty() {
                return false;
            }
            m.id = m.id.trim().into();
            if !now.is_empty() && m.id.is_empty() {
                m.id = format!("method-{}", Uuid::new_v4());
            }
            m.r#type = match m.r#type.trim() {
                t @ ("phone" | "sms" | "whatsapp" | "email" | "facebook" | "instagram"
                | "telegram" | "linkedin" | "website") => t,
                _ => "phone",
            }
            .into();
            true
        });
        if !now.is_empty() {
            if let Some(&i) = index.get(&c.id) {
                result[i] = c;
                continue;
            }
            index.insert(c.id.clone(), result.len());
        }
        result.push(c);
    }
    result
}
pub async fn contacts(db: &Database, id: &str) -> mongodb::error::Result<Vec<Contact>> {
    if id.is_empty() {
        return Ok(vec![]);
    }
    Ok(normalize(repo::load_contacts(db, id).await?, ""))
}
pub async fn save_contacts(
    db: &Database,
    id: &str,
    items: Vec<Contact>,
    remove: Option<&str>,
) -> mongodb::error::Result<Vec<Contact>> {
    let remove = remove.map(str::trim);
    if id.is_empty() || remove == Some("") {
        return Ok(vec![]);
    }
    let now = iso(OffsetDateTime::now_utc());
    let items = normalize(items, &now);
    Ok(normalize(
        repo::update_contacts(db, id, &items, remove, &now).await?,
        "",
    ))
}

pub async fn contact_profile(
    db: &Database,
    viewer: &Document,
    target: &str,
) -> Result<Value, Error> {
    let target = target.trim();
    let empty = json!({"user":null,"experiences":[],"hiddenFields":[]});
    if target.is_empty() {
        return Ok(empty);
    }
    let workspace = viewer
        .get("workspaceGroupId")
        .cloned()
        .unwrap_or(Bson::Null);
    let Some(mut user) = db
        .collection::<Document>("users")
        .find_one(doc! {"userId":target,"workspaceGroupId":{"$in":[null,workspace]}})
        .await?
    else {
        return Ok(empty);
    };
    let actor = text(viewer, "userId");
    let owner = actor == target;
    let friend =
        !owner && !actor.is_empty() && FriendshipFacts(db).pair_exists(target, actor).await?;
    // Sanitize the returned copy only, without modifying stored profile details.
    let mut hidden = Vec::new();
    if let Ok(groups) = user.get_array_mut("profileDetails") {
        for group in groups.iter_mut().filter_map(Bson::as_document_mut) {
            let Ok(rows) = group.get_array_mut("rows") else {
                continue;
            };
            rows.retain(|v| {
                let Some(row) = v.as_document() else {
                    return false;
                };
                let k = text(row, "labelKey");
                let selectable = k.starts_with("profile.details.")
                    || matches!(
                        k,
                        "profile.profession"
                            | "profile.experience.workplace"
                            | "profile.experience.school"
                    );
                let visible = !selectable
                    || owner
                    || row.get_str("privacy") == Ok("Public")
                    || friend && row.get_str("privacy") == Ok("Friends");
                if !visible && !hidden.iter().any(|v| v == k) {
                    hidden.push(k.to_owned());
                }
                visible
            });
        }
    }
    let mut value = game_card(&user);
    value["interfaceMode"] = json!(user.get_str("interfaceMode").ok());
    value["notificationPreferences"] = json!({"muted":user.get_document("notificationPreferences").and_then(|d|d.get_bool("muted"))==Ok(true)});
    value["impressions"] = impressions(db, &user).await?;
    let mut entries = experiences(db, target).await?;
    entries.retain(|v| {
        !hidden.iter().any(|key| {
            v["type"] == "Workspace" && key == "profile.experience.workplace"
                || v["type"] == "School" && key == "profile.experience.school"
        })
    });
    Ok(json!({"user":value,"hiddenFields":hidden,"experiences":entries}))
}
pub(super) fn chat_contact(peer: &Document, requested: &str, decided: Option<&str>) -> Contact {
    let id = text(peer, "userId");
    Contact {
        id: id.into(),
        user_id: id.into(),
        name: name(text(peer, "name")),
        gender: gender(text(peer, "gender")),
        initials: text(peer, "initials").into(),
        city: text(peer, "city").into(),
        avatar_url: peer
            .get_array("images")
            .ok()
            .and_then(|v| v.first())
            .and_then(Bson::as_str)
            .unwrap_or_default()
            .into(),
        created_at_iso: requested.into(),
        updated_at_iso: decided.unwrap_or(requested).into(),
        ..Default::default()
    }
}
pub(super) async fn contact_users(
    db: &Database,
    ids: HashSet<&str>,
) -> mongodb::error::Result<HashMap<String, Document>> {
    let mut users = HashMap::new();
    let mut rows=db.collection::<Document>("users").find(doc!{"userId":{"$in":ids.into_iter().collect::<Vec<_>>()}}).projection(doc!{"userId":1,"workspaceGroupId":1,"profileStatus":1,"deletedAtIso":1,"initials":1,"name":1,"gender":1,"city":1,"images":1,"contactRequestsPending":1}).await?;
    while let Some(row) = rows.try_next().await? {
        users.insert(text(&row, "userId").to_owned(), row);
    }
    Ok(users)
}
pub(super) fn available_peer(owner: &Document, peer: &Document) -> bool {
    text(peer, "deletedAtIso").is_empty()
        && !text(peer, "profileStatus").eq_ignore_ascii_case("deleted")
        && owner.get_str("workspaceGroupId").ok() == peer.get_str("workspaceGroupId").ok()
}
pub async fn snapshot(db: &Database, id: &str) -> Result<ContactChatAccessSnapshot, StatusCode> {
    if id.is_empty() || id == "anonymousUser" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let permissions = Permissions(db)
        .for_user(id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut ids = HashSet::from([id]);
    for r in &permissions {
        ids.insert(&r.left_user_id);
        ids.insert(&r.right_user_id);
    }
    let users = contact_users(db, ids)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut records = Vec::new();
    let owner = users.get(id);
    for r in permissions {
        let target = if r.left_user_id == id {
            &r.right_user_id
        } else {
            &r.left_user_id
        };
        let (Some(owner), Some(peer)) = (owner, users.get(target)) else {
            continue;
        };
        if !available_peer(owner, peer) {
            continue;
        }
        let contact = chat_contact(peer, &r.requested_at_iso, r.decided_at_iso.as_deref());
        records.push(ContactChatAccess {
            id: r.id,
            requested_by: r.requested_by,
            status: r.status,
            requested_at_iso: r.requested_at_iso,
            decided_at_iso: r.decided_at_iso,
            version: r.version,
            contact,
        });
    }
    records.sort_by(|a, b| b.requested_at_iso.cmp(&a.requested_at_iso));
    Ok(ContactChatAccessSnapshot {
        records,
        pending_count: owner
            .map(|u| count(u, "contactRequestsPending"))
            .unwrap_or_default(),
        contacts: contacts(db, id)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    })
}
