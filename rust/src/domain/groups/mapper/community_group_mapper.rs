use crate::domain::accounts::api::profile_distances::distance;
use crate::domain::accounts::mapper::community_group_profile_mapper::attention;
use mongodb::bson::{Bson, Document};
use myscoutee_base::{common::security::crypto::signatures::sha256, domain::accounts::count};
use serde_json::{Value, json};

pub fn text<'a>(d: &'a Document, key: &str) -> &'a str {
    d.get_str(key).unwrap_or_default()
}
pub fn bucket(m: &Document) -> &'static str {
    match text(m, "status") {
        "accepted" if text(m, "role") == "Admin" => "hosting",
        "accepted" => "participation",
        "pending" if text(m, "requestKind") == "invite" => "invitations",
        "pending" => "pending",
        "blocked" => "trash",
        "deleted"
            if matches!(m.get("requestKind"), None | Some(Bson::Null))
                && text(m, "communityAction") == "remove"
                && m.get("userId") == m.get("communityActor") =>
        {
            "trash"
        }
        _ => "",
    }
}
pub fn visible(g: &Document, m: &Document) -> bool {
    if text(g, "lifecycleStatus") == "deleted" {
        return false;
    }
    if matches!(text(m, "status"), "accepted" | "pending") {
        return true;
    }
    text(g, "lifecycleStatus") != "under-review"
        && text(g, "visibility") != "invitation"
        && (matches!(g.get("moderationStatus"), None | Some(Bson::Null))
            || text(g, "moderationStatus") == "accepted")
}

fn policy(g: &Document) -> Value {
    let Ok(p) = g.get_document("policy") else {
        return Value::Null;
    };
    let items=p.get_array("policies").ok().map(|items|items.iter().filter_map(Bson::as_document).map(|d|json!({
 "id":d.get("id"),"title":d.get("title"),"description":d.get("description"),"required":d.get("required")
 })).collect::<Vec<_>>());
    json!({"workspace":p.get_bool("workspace").unwrap_or(false),"enabled":p.get_bool("enabled").unwrap_or(false),
 "requiredFields":p.get("requiredFields"),"policiesEnabled":p.get("policiesEnabled"),"policies":items})
}

fn pending(g: &Document, m: &Document) -> i64 {
    match bucket(m) {
        "hosting" => count(g, "pendingMembers"),
        "invitations" => 1,
        _ => 0,
    }
}

pub fn workspace(g: &Document, m: &Document, u: &Document) -> Value {
    let kind = match text(g, "groupType") {
        "work" => "work",
        "community" => "community",
        _ => "dating",
    };
    let active = text(m, "status") == "accepted";
    let admin = active && text(m, "role") == "Admin";
    let updates = if active || text(m, "status") == "pending" {
        count(m, "communityUpdates") + pending(g, m)
    } else {
        0
    };
    let moderation = if admin {
        count(g, "moderationPending")
    } else {
        0
    };
    let revision = if admin {
        g.get("moderationQueueRevision")
            .filter(|v| !matches!(v, Bson::Null))
            .cloned()
            .unwrap_or(Bson::Int64(0))
    } else {
        Bson::Int64(0)
    };
    let activity = updates + moderation + if active { attention(u) } else { 0 };
    json!({"groupId":g.get("_id"),"profileId":u.get("userId"),"name":g.get("name"),"role":m.get("role"),
 "activity":activity,"policy":policy(g),"moderationPending":moderation,"moderationQueueRevision":revision,
 "category":g.get("category"),"membershipStatus":m.get("status"),"membersActivity":updates,"requestKind":m.get("requestKind"),"groupType":kind})
}

#[derive(Default)]
pub struct Members {
    pub accepted: i64,
    pub has_admin: bool,
}

pub fn group(
    g: &Document,
    owner: Option<&Document>,
    viewer: &Document,
    m: &Document,
    profile: &Document,
    members: &Members,
    counters: Value,
) -> Value {
    let mut row = workspace(g, m, profile);
    let obj = row.as_object_mut().unwrap();
    obj.remove("groupId");
    obj.remove("profileId");
    row["id"] = json!(g.get("_id"));
    for key in [
        "ownerUserId",
        "description",
        "imageUrl",
        "visibility",
        "createdAtIso",
        "updatedAtIso",
        "version",
        "moderationStatus",
        "lifecycleStatus",
    ] {
        row[key] = json!(g.get(key))
    }
    row["ownerName"] = owner.map_or_else(|| json!(""), |o| json!(o.get("name")));
    row["ownerAvatarUrl"] = json!(
        owner
            .and_then(|o| o.get_array("images").ok())
            .and_then(|v| v.first())
    );
    row["hideMembers"] = json!(g.get_bool("hideMembers").unwrap_or(false));
    row["organizerOnly"] = json!(m.get_bool("organizerOnly").unwrap_or(false));
    row["acceptedMembers"] = json!(members.accepted);
    row["pendingMembers"] = json!(pending(g, m));
    row["distanceKm"] = json!(owner.and_then(|o| distance(o, viewer)));
    row["canTakeOver"] = json!(
        text(g, "lifecycleStatus") == "under-review"
            && text(m, "status") == "accepted"
            && (text(m, "role") == "Admin" || !members.has_admin)
    );
    row["canRestoreGroup"] = json!(
        text(g, "lifecycleStatus") == "deleted"
            && text(m, "status") == "deleted"
            && bucket(m) == "trash"
            && text(m, "role") == "Admin"
    );
    row["menuCounters"] = counters;
    row["revision"] = json!(revision(&row));
    row
}

pub fn summary(mut row: Value) -> Value {
    let obj = row.as_object_mut().unwrap();
    for key in ["description", "policy", "menuCounters"] {
        obj.remove(key);
    }
    row
}

// The client keeps the Java record digest across deployments.
fn revision(row: &Value) -> String {
    let rendered = record(
        "Group",
        "id ownerUserId ownerName ownerAvatarUrl name description imageUrl category visibility hideMembers policy createdAtIso updatedAtIso version role membershipStatus requestKind organizerOnly acceptedMembers pendingMembers activity distanceKm moderationStatus moderationPending moderationQueueRevision membersActivity lifecycleStatus canTakeOver canRestoreGroup groupType menuCounters",
        row,
    );
    sha256(rendered.as_bytes())
        .trim_start_matches("sha256:")
        .to_owned()
}

fn record(name: &str, fields: &str, data: &Value) -> String {
    let items = fields
        .split_whitespace()
        .map(|k| format!("{k}={}", value(&data[k])))
        .collect::<Vec<_>>();
    format!("{name}[{}]", items.join(", "))
}

fn value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => format!("[{}]", a.iter().map(value).collect::<Vec<_>>().join(", ")),
        Value::Object(d) if d.contains_key("workspace") => record(
            "GroupPolicy",
            "workspace enabled requiredFields policiesEnabled policies",
            v,
        ),
        Value::Object(d) if d.contains_key("id") => {
            record("PolicyItemDto", "id title description required", v)
        }
        Value::Object(d) => {
            let items = "hosting participation pending invitations trash"
                .split_whitespace()
                .map(|k| format!("groups_{k}"))
                .filter_map(|k| d.get(&k).map(|n| format!("{k}={}", value(n))))
                .collect::<Vec<_>>();
            format!("{{{}}}", items.join(", "))
        }
        Value::Number(n) if n.is_f64() => format!("{:.1}", n.as_f64().unwrap()),
        _ => v.to_string(),
    }
}

pub fn member(m: &Document, u: &Document, actor: &str) -> Value {
    let id = match m.get("_id") {
        Some(Bson::ObjectId(oid)) => json!(oid.to_hex()),
        v => json!(v),
    };
    let avatar = u.get_array("images").ok().and_then(|v| v.first());
    let mut row = json!({"id":id,"userId":m.get("userId"),"statusText":"","avatarUrl":avatar,"profile":null,"involvements":[],
 "revision":m.get("updatedDate"),"invitedByActiveUser":m.get_str("invitedByUserId")==Ok(actor),"organizerOnly":m.get_bool("organizerOnly")==Ok(true),"votingEligible":m.get_bool("votingEligible")==Ok(true),
 "attendanceStatus":null,"checkedInAtIso":null,"checkedInByUserId":null,"checkedInTicketId":null});
    for key in ["name", "initials", "gender", "city"] {
        row[key] = json!(u.get(key))
    }
    for key in [
        "role",
        "status",
        "pendingSource",
        "requestKind",
        "invitedByUserId",
        "metAtIso",
        "actionAtIso",
        "metWhere",
        "managerGrantedByUserId",
    ] {
        row[key] = json!(m.get(key))
    }
    row
}
