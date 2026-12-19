use crate::domain::{
    community::service::case_participants::participant, groups::api::base_groups::BASE_IDS,
};
use futures_util::future::BoxFuture;
use mongodb::{Database, bson::Document, error::Result};
use myscoutee_base::domain::chat::{
    Chat,
    mapper::chat::{nullable, text},
};

pub fn allows<'a>(
    db: &'a Database,
    chat: &'a Chat,
    actor: &'a Document,
) -> BoxFuture<'a, Result<bool>> {
    Box::pin(async move {
        if chat.channel_type != "case" {
            return Ok(true);
        }
        if text(actor, "workspaceGroupId") != BASE_IDS[1] {
            return Ok(false);
        }
        let account =
            nullable(text(actor, "accountUserId")).unwrap_or_else(|| text(actor, "userId"));
        participant(db, &chat.owner_id, account, chat.case_offer_id.trim()).await
    })
}
