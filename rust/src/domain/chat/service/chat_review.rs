use super::case_chat_access_restriction::allows;
use mongodb::{Database, bson::Document};
use myscoutee_base::{
    common::bootstrap::Error,
    domain::chat::{
        ChatDirectory, ChatMessage, repository::queries::message,
        service::chat_directory::Directory,
    },
};
pub async fn report_evidence(
    db: &Database,
    profile: &Document,
    target: &str,
    chat_id: &str,
    message_id: &str,
) -> Result<Option<ChatMessage>, Error> {
    let reporter = profile.get_str("userId").unwrap_or_default();
    if [reporter, target, chat_id, message_id].contains(&"") {
        return Ok(None);
    }
    let Some(chat) = Directory(db)
        .find_by_owner_user_id_and_chat_id(reporter, chat_id)
        .await?
    else {
        return Ok(None);
    };
    if !chat.member_ids.iter().any(|id| id.trim() == target) || !allows(db, &chat, profile).await? {
        return Ok(None);
    }
    Ok(message(db, chat_id, message_id).await?.filter(|m| {
        m.sender_avatar
            .as_ref()
            .is_some_and(|s| s.id.trim() == target)
    }))
}

// Admin review is bounded to the original reporter's chat and the verified sender.
pub async fn reported(
    db: &Database,
    reporter: &str,
    target: &str,
    chat_id: &str,
    message_id: &str,
) -> Result<(Option<String>, Vec<serde_json::Value>), Error> {
    use myscoutee_base::domain::chat::repository::queries::message_page;
    use serde_json::json;
    let empty = (None, Vec::new());
    if [reporter, target, chat_id, message_id].contains(&"") {
        return Ok(empty);
    }
    let Some(chat) = Directory(db)
        .find_by_owner_user_id_and_chat_id(reporter, chat_id)
        .await?
    else {
        return Ok(empty);
    };
    if !chat.member_ids.iter().any(|id| id.trim() == target) {
        return Ok(empty);
    }
    if !message(db, chat_id, message_id).await?.is_some_and(|m| {
        m.id == message_id && m.sender_avatar.is_some_and(|s| s.id.trim() == target)
    }) {
        return Ok(empty);
    }
    let messages=message_page(db,chat_id,0,50).await?.into_iter().rev().map(|m|{
 let avatar=m.sender_avatar.as_ref();
 json!({"id":m.id,"sender":m.sender,"senderUserId":avatar.map(|s|&s.id),"senderInitials":avatar.map(|s|&s.initials),"senderGender":avatar.map(|s|&s.gender),"text":m.text,"time":m.time,"sentAtIso":m.sent_at_iso})
 }).collect();
    Ok((Some(chat.title), messages))
}
