use super::{
    impressions::impressions,
    profile_menu_counters::{activities, module_counters},
};
use axum::http::{StatusCode, Uri};
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use myscoutee_base::domain::accounts::{Principal, count, profile_strings};
use serde_json::{Value, json};

pub(super) fn text<'a>(d: &'a Document, k: &str) -> &'a str {
    d.get_str(k).unwrap_or_default().trim()
}
pub(super) fn rows<'a>(d: &'a Document, k: &str) -> impl Iterator<Item = &'a Document> {
    d.get_array(k)
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}

fn details(u: &Document) -> Vec<Value> {
    rows(u,"profileDetails").filter_map(|group|{
 let title=text(group,"title");
 if title.is_empty(){return None}
 let entries:Vec<Value>=rows(group,"rows").filter_map(|row|{
 let key=text(row,"labelKey");
 if key.is_empty(){return None}
 let privacy=match (key,text(row,"privacy")){("profile.gender",_)=>"Public",(_,"Hosts")=>"Private",(_,p)=>p};
 Some(json!({"labelKey":key,"value":text(row,"value"),"privacy":privacy,"options":profile_strings(row,"options")}))
 }).collect();
 Some(json!({"title":title,"rows":entries}))
 }).collect()
}

pub(super) async fn preferences(
    db: &Database,
    u: &Document,
) -> mongodb::error::Result<super::super::dto::auth_dtos::UserGameFilterPreferences> {
    use super::super::{
        dto::auth_dtos::UserGameFilterPreferences, repository::user_filter_preferences,
    };
    if let Some(saved) = user_filter_preferences::preferences(db, text(u, "userId")).await? {
        return Ok(saved);
    }
    let genders = match text(u, "gender") {
        "man" => vec!["woman".to_string()],
        "woman" => vec!["man".to_string()],
        _ => vec![],
    };
    let value = UserGameFilterPreferences {
        age_min: Some(18),
        age_max: Some(120),
        height_min_cm: Some(40),
        height_max_cm: Some(250),
        genders,
        ..Default::default()
    };
    Ok(value)
}
pub fn read(
    db: Database,
    p: Principal,
    uri: Uri,
    result: Value,
) -> BoxFuture<'static, Result<Value, StatusCode>> {
    Box::pin(async move {
        if let Some(user) = p.user.as_ref()
            && myscoutee_base::domain::accounts::query(&uri, "userId")
                .is_none_or(|s| s.trim().is_empty())
        {
            crate::domain::email::service::scheduled_message_task::touch_user_activity(&db, user)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        }
        let value = load(&db, &p, &uri, result)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        if uri.path() == "/auth/me/profile-ext" {
            return super::community_group_profiles::extended(&db, p, &uri, value).await;
        }
        Ok(value)
    })
}
fn profile_fields(u: &Document, result: &mut Value) {
    for key in
        "birthday height physique horoscope statusText hostTier traitLabel".split_whitespace()
    {
        result[key] = text(u, key).into()
    }
    result["age"] = count(u, "age").into();
    result["profileFormVersion"] = count(u, "profileFormVersion").into();
    result["affinity"] = json!(u.get("affinity"));
    result["languages"] = json!(profile_strings(u, "languages"));
    result["profileDetails"] = Value::Array(details(u));
}

pub fn game_card(u: &Document) -> Value {
    let mut value = Principal::profile_fields(u, false, u.get_bool("operator") == Ok(true));
    profile_fields(u, &mut value);
    value["activities"] = activities(u);
    value.as_object_mut().unwrap().remove("counterOverrides");
    for key in ["impressions", "interfaceMode", "notificationPreferences"] {
        value[key] = Value::Null;
    }
    value
}

pub(super) async fn load(
    db: &Database,
    p: &Principal,
    _uri: &Uri,
    mut result: Value,
) -> mongodb::error::Result<Value> {
    let empty = Document::new();
    let u = p.user.as_ref().unwrap_or(&empty);
    profile_fields(u, &mut result);
    result["filterPreferences"] = Value::Null;
    result["impressions"] = Value::Null;
    let account_id = text(u, "accountUserId");
    let parent;
    let account = if account_id.is_empty() {
        u
    } else {
        parent = db
            .collection::<Document>("users")
            .find_one(doc! {"userId":account_id})
            .await?;
        parent.as_ref().unwrap_or(&empty)
    };
    if p.user.is_some() {
        result["filterPreferences"] = json!(preferences(db, u).await?);
        result["impressions"] = impressions(db, u).await?;
    } else if p.operator {
        result["hostTier"] = "Operator".into();
        result["statusText"] = "Operator workspace".into()
    }
    result["activities"] = activities(u);
    let menu = menu_counters(u, account, &result["activities"]);
    result["filterCount"] = menu["game"].clone();
    result["counterOverrides"] = menu;
    Ok(result)
}
pub async fn save_profile(
    login: &myscoutee_base::domain::accounts::AccountLogin,
    mut a: myscoutee_base::domain::accounts::auth::Authenticated,
    uri: &Uri,
    body: Value,
) -> Result<Option<Value>, StatusCode> {
    use super::{impressions::stored_impressions, user_experience_profiles};
    use crate::domain::{
        affinity::service::{
            absolute_affinity::absolute_user, affinity_recompute_task::user_changed,
        },
        platform::service::job_group_scope::job_group,
    };
    use mongodb::bson;
    use myscoutee_base::domain::accounts::profile::{commit, prepare};
    let storage = StatusCode::SERVICE_UNAVAILABLE;
    let extended = uri.path() == "/auth/me/profile-ext";
    let input = if extended { &body["profile"] } else { &body };
    if input["id"].as_str().is_none_or(|id| id.trim().is_empty()) {
        return Ok(None);
    }
    let mut fields = prepare(&a, input).await?;
    let request = bson::to_document(input).map_err(|_| StatusCode::BAD_REQUEST)?;
    for key in [
        "birthday",
        "height",
        "physique",
        "horoscope",
        "statusText",
        "hostTier",
        "traitLabel",
        "headline",
        "about",
    ] {
        fields.insert(key, request.get_str(key).unwrap_or_default());
    }
    for key in ["age", "completion", "profileFormVersion"] {
        fields.insert(key, count(&request, key) as i32);
    }
    fields.insert("languages", profile_strings(&request, "languages"));
    fields.insert(
        "profileDetails",
        bson::to_bson(&details(&request)).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    fields.insert(
        "impressions",
        stored_impressions(&request).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    let mut updated = a.principal.user.clone().ok_or(StatusCode::NOT_FOUND)?;
    let completing_registration = text(&updated, "profileStatus") == "onboarding";
    updated.extend(fields.clone());
    if input["age"].is_null() {
        updated.remove("age");
    }
    let group = job_group(&a.db, &updated).await.map_err(|_| storage)?;
    let score = absolute_user(&a.db, &updated).await.map_err(|_| storage)?;
    fields.insert("affinity", score);
    let value = commit(&mut a, fields, group).await?;
    let u = a.principal.user.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    if completing_registration
        && text(u, "profileStatus") != "onboarding"
        && text(u, "status") == "A"
    {
        crate::domain::notifications::service::role_notification::member_joined(
            login.roles(a.demo),
            u,
        )
        .await
        .map_err(|_| storage)?;
    }
    user_changed(&a.db, u).await.map_err(|_| storage)?;
    myscoutee_base::domain::accounts::profile::record_update(
        &a,
        group,
        "profile.fill.sampled",
        Some(count(u, "completion")),
    )
    .await;
    let mut value = load(&a.db, &a.principal, uri, value)
        .await
        .map_err(|_| storage)?;
    if let Some(obj) = value.as_object_mut() {
        for key in ["filterCount", "filterPreferences", "counterOverrides"] {
            obj.remove(key);
        }
    }
    if extended {
        let entries = doc! {"entries":bson::to_bson(&body["experienceEntries"]).map_err(|_|StatusCode::BAD_REQUEST)?};
        user_experience_profiles::save(&a.db, u, &entries)
            .await
            .map_err(|_| storage)?;
    }
    Ok(Some(value))
}

pub(super) fn menu_counters(u: &Document, account: &Document, activity: &Value) -> Value {
    let mut menu = activity.clone();
    if !text(u, "accountUserId").is_empty() {
        let mut shared = activities(account);
        for key in "cars accommodation supplies tickets contacts asset notifications contactRequestsPending".split_whitespace(){menu[key]=shared[key].take()}
    }
    menu["menuCounters"] = module_counters(u, account, &menu);
    menu
}

pub async fn query_menu_counters(db: &Database, uid: &str) -> mongodb::error::Result<Value> {
    let users = db.collection::<Document>("users");
    let u = users
        .find_one(doc! {"userId":uid})
        .await?
        .unwrap_or_default();
    let parent;
    let account = if let Ok(id) = u.get_str("accountUserId") {
        parent = users
            .find_one(doc! {"userId":id})
            .await?
            .unwrap_or_default();
        &parent
    } else {
        &u
    };
    Ok(menu_counters(&u, account, &activities(&u)))
}
