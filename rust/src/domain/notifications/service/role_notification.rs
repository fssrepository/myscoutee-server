use mongodb::bson::Document;
use myscoutee_base::{
    common::bootstrap::Error,
    domain::notifications::service::{RoleEvent, RolePublisher},
};

pub async fn member_joined(p: RolePublisher<'_>, member: &Document) -> Result<(), Error> {
    let value = |k: &str| member.get_str(k).unwrap_or_default().trim();
    if member.get_bool("operator").unwrap_or(false)
        || p.settings.is_admin_email(value("email"))
        || !value("workspaceGroupId").is_empty()
        || !value("accountUserId").is_empty()
    {
        return Ok(());
    }
    p.publish(RoleEvent {
        kind: "node-member-joined",
        id: value("userId"),
        operators: true,
        admins: true,
        title: "New node member",
        body: "A new member completed registration on this node.",
        admin_target: "stats",
        ..Default::default()
    })
    .await
}

pub async fn moderation_submitted(
    p: RolePublisher<'_>,
    report: bool,
    id: &str,
) -> Result<(), Error> {
    let (kind, title, body, admin_target) = if report {
        (
            "report-submitted",
            "New report",
            "A report is waiting for review.",
            "reports",
        )
    } else {
        (
            "feedback-submitted",
            "New feedback",
            "A member sent feedback.",
            "feedback",
        )
    };
    p.publish(RoleEvent {
        kind,
        id,
        title,
        body,
        admins: true,
        admin_target,
        ..Default::default()
    })
    .await
}
