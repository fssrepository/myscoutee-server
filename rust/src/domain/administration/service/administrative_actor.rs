use crate::domain::{
    administration::dto::admin_dtos::AdminUser, groups::api::base_groups::BASE_IDS,
};
use axum::http::StatusCode;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::domain::accounts::{AccountLogin, auth::Authenticated, profile_strings};
pub struct Administrator {
    pub user: AdminUser,
    pub group: Option<String>,
}

async fn lookup(db: &Database, id: &str) -> Result<Option<Document>, StatusCode> {
    if id.is_empty() {
        return Ok(None);
    }
    db.collection::<Document>("users").find_one(doc!{"userId":id}).projection(doc!{"accountUserId":1,"workspaceGroupId":1,"hostTier":1,"name":1,"initials":1,"headline":1,"about":1,"images":1}).await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)
}
fn text<'a>(u: Option<&'a Document>, key: &str) -> &'a str {
    u.and_then(|d| d.get_str(key).ok())
        .unwrap_or_default()
        .trim()
}
fn apply(admin: &mut AdminUser, user: Option<&Document>) {
    let Some(row) = user else { return };
    for (key, field) in [
        ("name", &mut admin.name),
        ("initials", &mut admin.initials),
        ("headline", &mut admin.headline),
        ("about", &mut admin.about),
    ] {
        let v = text(user, key);
        if !v.is_empty() {
            *field = v.into()
        }
    }
    if row.get_array("images").is_ok() {
        admin.images = profile_strings(row, "images")
    }
}
fn initials(email: &str) -> String {
    let s: String = email
        .split('@')
        .next()
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || ".-_".contains(c))
        .filter_map(|s| s.chars().next()?.to_uppercase().next())
        .take(2)
        .collect();
    if s.is_empty() { "AD".to_owned() } else { s }
}
pub async fn resolve(
    login: &AccountLogin,
    a: &Authenticated,
    requested: &str,
) -> Result<Administrator, StatusCode> {
    let requested = requested.trim();
    let denied = StatusCode::FORBIDDEN;
    let firebase = login.config.firebase_enabled();
    let email = a.principal.actor.email.trim();
    if firebase {
        if !a.principal.admin || !login.roles(a.demo).settings.is_admin_email(email) {
            return Err(denied);
        }
    } else if !a.demo {
        return Err(denied);
    }
    let chosen = lookup(&a.db, requested).await?;
    let account = text(chosen.as_ref(), "accountUserId");
    let account = if account.is_empty() {
        requested
    } else {
        account
    };
    let (id, name, letters, mail) = if firebase {
        (email, email, initials(email), email)
    } else if account == "admin-demo-noel" {
        (
            account,
            "Noel Safety",
            "NS".to_owned(),
            "admin2@myscoutee.local",
        )
    } else {
        (
            "admin-demo-ava",
            "Ava Moderation",
            "AM".to_owned(),
            "admin1@myscoutee.local",
        )
    };
    let mut admin = AdminUser {
        id: id.into(),
        name: name.into(),
        initials: letters,
        email: mail.into(),
        headline: "Moderation workspace".into(),
        about: "Reviews reports, feedback, and support chats.".into(),
        images: vec![],
    };
    let stored = if requested == id {
        None
    } else {
        lookup(&a.db, id).await?
    };
    let mut current = if requested == id {
        chosen.as_ref()
    } else {
        stored.as_ref()
    };
    apply(&mut admin, current);
    if !requested.is_empty() && requested != id {
        current = chosen.as_ref();
        if text(current, "accountUserId") != id
            || !BASE_IDS.contains(&text(current, "workspaceGroupId"))
            || !text(current, "hostTier").eq_ignore_ascii_case("Admin")
        {
            return Err(denied);
        }
        admin.id = requested.into();
        apply(&mut admin, current);
    }
    let group = text(current, "workspaceGroupId");
    Ok(Administrator {
        user: admin,
        group: (!group.is_empty()).then(|| group.to_owned()),
    })
}
