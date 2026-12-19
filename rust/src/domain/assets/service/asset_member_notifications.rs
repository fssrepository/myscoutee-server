use super::{
    asset_requests::{asset_requests, booking_scope, deleted_request, request_id, request_kind},
    asset_scoped_members::ScopedAssetChange,
    asset_tickets::{optional, text},
};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::distinct_ids,
    domain::notifications::{NotificationDelivery, NotificationIntent},
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) async fn responsible_users(
    db: &Database,
    asset: &Document,
) -> mongodb::error::Result<Vec<String>> {
    let mut ids = Vec::new();
    if text(asset, "ownerReleasedAtIso").is_empty() {
        ids.push(text(asset, "ownerUserId").to_string());
    }
    let mut rows=db.collection::<Document>("activityMembers").find(doc!{"ownerType":"asset","ownerId":text(asset,"assetId"),"role":{"$in":["Manager","Admin"]},"status":"accepted"}).projection(doc!{"userId":1}).await?;
    while let Some(row) = rows.try_next().await? {
        ids.push(text(&row, "userId").to_string());
    }
    Ok(distinct_ids(ids.iter().map(String::as_str)))
}

fn request_key(req: &Document) -> String {
    let id = request_id(req);
    if !id.is_empty() {
        return id;
    }
    let (event, stage) = booking_scope(req);
    [
        request_kind(text(req, "requestKind")),
        text(req, "userId"),
        event,
        stage,
    ]
    .join(":")
}

pub(super) fn asset_title(asset: &Document) -> &str {
    optional(text(asset, "title")).unwrap_or("This asset")
}
struct Notice<'a> {
    asset: &'a Document,
    req: &'a Document,
    actor: &'a str,
}
impl Notice<'_> {
    fn build(
        &self,
        kind: &str,
        scope: &str,
        action: &str,
        recipients: Vec<String>,
        title: &str,
        body: &str,
    ) -> NotificationIntent {
        let Self { asset, req, actor } = *self;
        let logo = "/assets/logo/heart.webp";
        let id = text(asset, "assetId");
        let uid = text(req, "userId");
        let rid = request_key(req);
        let (event, stage) = booking_scope(req);
        let mut payload: BTreeMap<String, String> = [
            ("assetId", id),
            ("assetTitle", asset_title(asset)),
            ("eventId", event),
            ("subEventId", stage),
            ("requestId", rid.as_str()),
            ("requestKind", request_kind(text(req, "requestKind"))),
            ("memberUserId", uid),
            ("memberName", optional(text(req, "name")).unwrap_or(uid)),
            ("membershipAction", action),
            ("senderUserId", actor),
            ("notification_tone", "accent"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        if matches!(action, "invited" | "requested") {
            payload.insert(
                "notification_status_badge_fallback".into(),
                "Pending".into(),
            );
            payload.insert("notification_status_badge_tone".into(), "accent".into());
            if let Some(at) = optional(text(req, "requestedAtIso")) {
                payload.insert("requestedAtIso".into(), at.into());
            }
        }
        if kind == "asset-invitation-accepted" {
            payload.insert("acceptedAtIso".into(), text(asset, "updatedDate").into());
        }
        NotificationIntent {
            r#type: kind.into(),
            entity_type: "asset".into(),
            entity_id: id.into(),
            recipient_scope: scope.into(),
            recipient_user_ids: recipients,
            title: title.into(),
            body: body.into(),
            click_url: "/game".into(),
            icon_url: optional(text(asset, "imageUrl")).unwrap_or(logo).into(),
            badge_url: logo.into(),
            tag: format!("{kind}-{id}-{rid}"),
            payload,
            created_user: actor.into(),
            ..Default::default()
        }
    }
}

fn member_notices(
    before: &Document,
    after: &Document,
    event: &str,
    stage: &str,
    actor: &str,
    managers: &[String],
) -> Vec<NotificationIntent> {
    let mut notices = Vec::new();
    let mut previous = HashMap::new();
    let mut current = HashMap::new();
    let mut participants = managers.to_vec();
    for req in asset_requests(before).filter(|r| !deleted_request(r)) {
        previous.insert(request_key(req), req);
        if text(req, "status") == "accepted" {
            participants.push(text(req, "userId").into());
        }
    }
    let title = asset_title(after);
    for req in asset_requests(after).filter(|r| !deleted_request(r)) {
        let key = request_key(req);
        let uid = text(req, "userId");
        let old = previous.get(&key);
        current.insert(key, req);
        if uid.is_empty() || text(req, "requestKind") == "manual" {
            continue;
        }
        let name = optional(text(req, "name")).unwrap_or(uid);
        let invite = text(req, "requestKind") == "invite";
        let n = Notice {
            asset: after,
            req,
            actor,
        };
        let pending = old.is_some_and(|r| text(r, "status") != "accepted");
        if text(req, "status") == "accepted" {
            if pending && uid == actor && invite {
                notices.push(n.build(
                    "asset-invitation-accepted",
                    "asset-responsible-users",
                    "accepted",
                    managers.to_vec(),
                    "Asset invitation accepted",
                    &format!("{name} accepted the invitation to use {title}."),
                ));
            }
            continue;
        }
        let (root, sub) = booking_scope(req);
        if root.is_empty()
            || sub.is_empty()
            || !event.is_empty() && (root != event || sub != stage)
            || pending
        {
            continue;
        }
        if invite {
            notices.push(n.build(
                "asset-member-invite",
                "asset-invitee",
                "invited",
                vec![uid.into()],
                title,
                "Asset invitation",
            ));
        } else {
            let recipients = managers
                .iter()
                .filter(|id| id.as_str() != uid)
                .cloned()
                .collect();
            notices.push(n.build(
                "asset-admin-join-request",
                "asset-responsible-users",
                "requested",
                recipients,
                title,
                &format!("{name} requested access · {title}"),
            ));
        }
    }
    let title = asset_title(before);
    for old in asset_requests(before) {
        let key = request_id(old);
        let uid = text(old, "userId");
        if key.is_empty()
            || uid.is_empty()
            || deleted_request(old)
            || text(old, "requestKind") == "manual"
        {
            continue;
        }
        let accepted = text(old, "status") == "accepted";
        let invite = text(old, "requestKind") == "invite";
        if let Some(req) = current.get(&key) {
            if !accepted && text(req, "status") == "accepted" && uid != actor {
                notices.push(
                    Notice {
                        asset: after,
                        req,
                        actor,
                    }
                    .build(
                        "asset-member-request-accepted",
                        "asset-member",
                        "accepted",
                        vec![uid.into()],
                        "Borrow accepted",
                        asset_title(after),
                    ),
                );
            }
            continue;
        }
        let n = Notice {
            asset: before,
            req: old,
            actor,
        };
        let name = optional(text(old, "name")).unwrap_or(uid);
        if uid == actor {
            if accepted {
                notices.push(n.build(
                    "asset-member-left",
                    "asset-members",
                    "left",
                    participants.clone(),
                    "Asset member left",
                    &format!("{name} left {title}."),
                ));
            } else if invite {
                notices.push(n.build(
                    "asset-invitation-declined",
                    "asset-responsible-users",
                    "declined",
                    managers.to_vec(),
                    "Asset invitation declined",
                    &format!("{name} declined the invitation to use {title}."),
                ));
            }
            continue;
        }
        let (kind, action, heading, body) = if accepted {
            (
                "asset-member-removed",
                "removed",
                "Asset membership removed",
                format!("You were removed from {title}."),
            )
        } else if invite {
            (
                "asset-member-invitation-withdrawn",
                "invitation-withdrawn",
                "Asset request updated",
                format!("Your invitation to use {title} was withdrawn."),
            )
        } else {
            (
                "asset-member-request-declined",
                "declined",
                "Asset request updated",
                format!("Your request to use {title} was declined."),
            )
        };
        notices.push(n.build(
            kind,
            "asset-member",
            action,
            vec![uid.into()],
            heading,
            &body,
        ));
    }
    notices
}

impl ScopedAssetChange {
    pub async fn notify(
        &self,
        db: &Database,
        event: &str,
        stage: &str,
        actor: &str,
        outbox: &impl NotificationDelivery,
    ) -> Result<(), StatusCode> {
        let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
        let managers = responsible_users(db, &self.after).await.map_err(storage)?;
        let notices = member_notices(&self.before, &self.after, event, stage, actor, &managers);
        deliver_member_notices(db, outbox, actor, notices).await
    }
}
async fn deliver_member_notices(
    db: &Database,
    outbox: &impl NotificationDelivery,
    actor: &str,
    notices: Vec<NotificationIntent>,
) -> Result<(), StatusCode> {
    let storage = |_| StatusCode::SERVICE_UNAVAILABLE;
    let ids = distinct_ids(
        notices
            .iter()
            .flat_map(|n| n.recipient_user_ids.iter().map(String::as_str)),
    );
    if ids.is_empty() {
        return Ok(());
    }
    let mut users = db
        .collection::<Document>("users")
        .find(doc! {"userId":{"$in":ids}})
        .projection(doc! {"userId":1,"status":1,"profileStatus":1})
        .await
        .map_err(storage)?;
    let mut active = HashSet::new();
    while let Some(r) = users.try_next().await.map_err(storage)? {
        let uid = text(&r, "userId");
        if uid != actor && super::assets::asset_user_active(&r) {
            active.insert(uid.to_owned());
        }
    }
    for mut n in notices {
        n.recipient_user_ids = distinct_ids(
            n.recipient_user_ids
                .iter()
                .filter(|id| active.contains(*id))
                .map(String::as_str),
        );
        if !n.recipient_user_ids.is_empty() {
            outbox
                .enqueue(&n)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        }
    }
    Ok(())
}

pub(super) async fn notify_asset_manager(
    db: &Database,
    asset: &Document,
    actor: &str,
    target: &str,
    name: &str,
    revoke: bool,
    audience: &super::assets::AssetAudience,
    outbox: &impl NotificationDelivery,
) -> Result<(), StatusCode> {
    let ids = responsible_users(db, asset)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let recipients = distinct_ids(
        std::iter::once(target).chain(
            ids.iter()
                .map(String::as_str)
                .filter(|&uid| uid != actor && audience.active(uid)),
        ),
    );
    let id = text(asset, "assetId");
    let title = asset_title(asset);
    let name = optional(name).unwrap_or("A member");
    let (kind, change) = if revoke {
        ("asset-manager-revoked", " is no longer a manager of ")
    } else {
        ("asset-manager-promoted", " can now help manage ")
    };
    let logo = "/assets/logo/heart.webp";
    let n = NotificationIntent {
        r#type: kind.into(),
        entity_type: "asset".into(),
        entity_id: id.into(),
        recipient_scope: "asset-active-managers".into(),
        recipient_user_ids: recipients,
        title: "Asset manager updated".into(),
        body: format!("{name}{change}{title}."),
        click_url: "/game".into(),
        icon_url: optional(text(asset, "imageUrl")).unwrap_or(logo).into(),
        badge_url: logo.into(),
        tag: format!("{kind}-{id}-{target}"),
        created_user: actor.into(),
        payload: [
            ("assetId", id),
            ("assetTitle", title),
            ("memberUserId", target),
            ("targetUserId", target),
            ("actorUserId", actor),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
        ..Default::default()
    };
    outbox
        .enqueue(&n)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(())
}

pub(super) async fn assignment_notices(
    db: &Database,
    outbox: &impl NotificationDelivery,
    asset: &Document,
    event: &str,
    stage: &str,
    previous: &str,
    successor: &str,
    payment: &str,
) -> Result<(), StatusCode> {
    let (id, title) = (text(asset, "assetId"), asset_title(asset));
    let logo = "/assets/logo/heart.webp";
    let icon = optional(text(asset, "imageUrl")).unwrap_or(logo);
    let actor = optional(successor).unwrap_or(previous);
    let mut notices = vec![];
    let recipients: Vec<_> = asset_requests(asset)
        .filter(|r| super::asset_member_action::scoped_borrower(r, event, stage))
        .map(|r| text(r, "userId"))
        .filter(|u| *u != actor && *u != previous)
        .map(str::to_string)
        .collect();
    if !recipients.is_empty() {
        let mut payload: BTreeMap<String, String> = [
            ("assetId", id),
            ("assetTitle", title),
            ("ownerId", event),
            ("eventId", event),
            ("subEventId", stage),
            ("resourceType", text(asset, "type")),
            ("previousManagerUserId", previous),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let (action, heading, body) = if successor.is_empty() {
            let heading = "notification.asset.takeover.required.title";
            let body = "notification.asset.takeover.required.message";
            payload.insert("notification_tone".into(), "warning".into());
            payload.insert("notification_title_key".into(), heading.into());
            payload.insert("notification_message_key".into(), body.into());
            ("takeover-required", heading, body.to_owned())
        } else {
            let profiles = super::asset_requests::request_profiles(db, &[actor])
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let name = profiles
                .get(actor)
                .and_then(|u| optional(text(u, "name")))
                .unwrap_or("A member");
            payload.insert("notification_tone".into(), "accent".into());
            payload.insert("managerUserId".into(), actor.into());
            (
                "taken-over",
                "Asset manager changed",
                format!("{name} took over {title}."),
            )
        };
        payload.insert("membershipAction".into(), action.into());
        let kind = format!("asset-assignment-{action}");
        notices.push(NotificationIntent {
            r#type: kind.clone(),
            entity_type: "asset".into(),
            entity_id: id.into(),
            recipient_scope: "asset-scoped-members".into(),
            recipient_user_ids: recipients,
            title: heading.into(),
            body,
            click_url: "/game".into(),
            icon_url: icon.into(),
            badge_url: logo.into(),
            tag: format!("{kind}-{id}-{event}-{stage}"),
            payload,
            created_user: actor.into(),
            ..Default::default()
        });
    }
    if !payment.is_empty() {
        let payload = [
            ("paymentId", payment),
            ("sourceId", id),
            ("assetId", id),
            ("assetTitle", title),
            ("eventId", event),
            ("subEventId", stage),
            ("refundRequestStatus", "approved"),
            ("refundStatus", "full"),
            ("paymentStatus", "refunded"),
            ("refundReason", "asset-manager-takeover"),
            (
                "notification_title_key",
                "notification.kind.payment-refund-approved.title",
            ),
            (
                "notification_message_key",
                "notification.payment.refund.takeover.message",
            ),
            ("notification_tone", "accent"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        notices.push(NotificationIntent {
            r#type: "payment-refund-approved".into(),
            entity_type: "payment".into(),
            entity_id: payment.into(),
            recipient_scope: "app-admin-payment-participant".into(),
            recipient_user_ids: vec![previous.into()],
            title: "Payment refunded".into(),
            body: format!(
                "Your payment for {title} was refunded because the Asset was taken over."
            ),
            click_url: "/game".into(),
            icon_url: icon.into(),
            badge_url: logo.into(),
            tag: format!("payment-refund-approved-{payment}"),
            payload,
            created_user: String::new(),
            ..Default::default()
        });
    }
    deliver_member_notices(db, outbox, actor, notices).await
}
