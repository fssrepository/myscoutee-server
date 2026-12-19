use super::{
    community_group_admission::{new_member, visible_group},
    community_group_reads::{actor, read},
};
use crate::domain::{
    accounts::repository::community_group_profiles::apply_policy,
    content::service::content_moderation::register_group,
    events::service::community_membership::register,
    groups::{
        dto::community_group_dtos::Save,
        mapper::community_group_mapper::{bucket, text},
    },
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
    options::ReturnDocument,
};
use myscoutee_base::common::{distinct_ids, iso};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

const STORAGE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const FIELDS: &str = "profile.name profile.city profile.birthday profile.height profile.physique profile.languages profile.profession profile.experience.workplace profile.experience.school profile.horoscope profile.details.interest profile.details.drinking profile.details.smoking profile.details.workout profile.details.pets profile.details.familyPlans profile.details.children profile.details.loveStyle profile.details.communicationStyle profile.details.sexualOrientation profile.gender profile.details.religion profile.details.values";

fn valid(q: &Save) -> bool {
    !q.name.trim().is_empty()
        && q.name.chars().count() <= 20
        && q.description
            .as_deref()
            .is_none_or(|s| s.encode_utf16().count() <= 4000)
        && matches!(
            q.category.as_str(),
            "friends" | "work" | "sport" | "learning" | "hobbies" | "neighbourhood"
        )
        && matches!(q.visibility.as_str(), "public" | "private" | "invitation")
        && matches!(
            q.group_type.as_deref(),
            None | Some("dating" | "work" | "community")
        )
        && q.policy
            .required_fields
            .iter()
            .all(|key| FIELDS.split_whitespace().any(|k| k == key))
}

pub async fn save(db: &Database, profile: &Document, q: Save) -> Result<Value, StatusCode> {
    let account = actor(db, profile).await?;
    if !valid(&q) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let uid = text(&account, "userId");
    let mut id = q.id.unwrap_or_default();
    let mut kind = "dating";
    let create = id.trim().is_empty();
    if create {
        id = Uuid::new_v4().to_string();
    } else {
        let (g, member) = visible_group(db, &id, uid).await?;
        if text(&g, "lifecycleStatus") == "under-review"
            || !member.as_ref().is_some_and(|m| bucket(m) == "hosting")
        {
            return Err(StatusCode::FORBIDDEN);
        }
        kind = match text(&g, "groupType") {
            "work" => "work",
            "community" => "community",
            _ => "dating",
        };
    }
    let p = q.policy;
    let required = distinct_ids(p.required_fields.iter().map(String::as_str));
    let policies = p
        .policies
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .map(|item| {
            let mut policy = doc! {};
            for (k, v) in [
                ("id", item.id),
                ("title", item.title),
                ("description", item.description),
            ] {
                if let Some(v) = v {
                    policy.insert(k, v);
                }
            }
            if let Some(v) = item.required {
                policy.insert("required", v);
            }
            policy
        })
        .collect::<Vec<_>>();
    let now = iso(OffsetDateTime::now_utc());
    let mut g = doc! {"name":q.name.trim(),"description":q.description.as_deref().unwrap_or_default().trim(),"category":q.category,"visibility":q.visibility,"hideMembers":q.hide_members,"groupType":q.group_type.as_deref().unwrap_or(kind),"updatedAtIso":&now,
    "policy":{"workspace":p.workspace,"enabled":p.enabled,"requiredFields":required.clone(),"policiesEnabled":p.policies_enabled.unwrap_or(false),"policies":policies}};
    if let Some(url) = &q.image_url {
        g.insert("imageUrl", url);
    }
    let groups = db.collection::<Document>("communityGroups");
    if create {
        g.extend(doc!{"_id":&id,"ownerUserId":uid,"createdAtIso":now,"version":0i64,"pendingMembers":0i64});
        groups.insert_one(&g).await.map_err(|_| STORAGE)?;
        register(db, new_member(&g, uid, "Admin", "accepted", "", uid), None).await?;
    } else {
        let mut update = doc! {"$set":g,"$inc":{"version":1i64}};
        if q.image_url.is_none() {
            update.insert("$unset", doc! {"imageUrl":1});
        }
        g = groups
            .find_one_and_update(doc! {"_id":&id,"version":q.version}, update)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| STORAGE)?
            .ok_or(StatusCode::CONFLICT)?;
    }
    if p.workspace {
        apply_policy(db, &id, p.enabled, &required)
            .await
            .map_err(|_| STORAGE)?;
    }
    register_group(db, &g).await?;
    read(
        db,
        &doc! {"accountUserId":uid},
        Default::default(),
        Some(&id),
        false,
    )
    .await
}
