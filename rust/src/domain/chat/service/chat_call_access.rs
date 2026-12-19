use super::resource_chat_member_pages::member_owner;
use crate::domain::access::security::member_policy_facts::can_manage_members;
use futures_util::future::BoxFuture;
use mongodb::{Database, bson::Document, error::Result};
use myscoutee_base::domain::chat::{
    Chat,
    mapper::chat::{nullable, text},
};

pub fn can_moderate<'a>(
    db: &'a Database,
    chat: &'a Chat,
    u: &'a Document,
) -> BoxFuture<'a, Result<bool>> {
    Box::pin(async move {
        let owner = member_owner(chat);
        if owner.is_empty() {
            return Ok(false);
        }
        let parts = chat
            .owner_id
            .split(':')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let event = nullable(&chat.event_id).unwrap_or_else(|| match owner {
            "event" => chat.owner_id.trim(),
            "subEvent" if parts.len() < 2 => "",
            _ => parts.first().copied().unwrap_or_default(),
        });
        let actor = text(u, "userId");
        let group = text(u, "workspaceGroupId");
        if can_manage_members(db, "event", event, actor, group).await? {
            return Ok(true);
        }
        if owner != "group" {
            return Ok(false);
        }
        let resource = nullable(&chat.group_id)
            .map(str::to_owned)
            .unwrap_or_else(|| parts.get(2..).unwrap_or_default().join(":"));
        can_manage_members(db, "group", &resource, actor, group).await
    })
}
