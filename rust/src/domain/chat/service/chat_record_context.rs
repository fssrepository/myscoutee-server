use super::resource_chat_member_pages::member_owner;
use myscoutee_base::domain::chat::{Chat, mapper::chat::nullable};

#[derive(Default)]
pub(super) struct OwnerParts {
    pub kind: &'static str,
    pub event: String,
    pub sub: String,
    pub group: String,
}
pub(super) fn owner_parts(chat: &Chat) -> OwnerParts {
    let kind = member_owner(chat);
    let owner = chat.owner_id.trim();
    if kind.is_empty() {
        return OwnerParts::default();
    }
    let ids: Vec<_> = owner
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut key = OwnerParts {
        kind,
        event: chat.event_id.trim().into(),
        ..Default::default()
    };
    match kind {
        "group" => {
            if key.event.is_empty() {
                key.event = ids.first().copied().unwrap_or_default().into()
            }
            key.sub = nullable(&chat.sub_event_id)
                .or_else(|| ids.get(1).copied())
                .unwrap_or_default()
                .into();
            key.group = nullable(&chat.group_id)
                .map(str::to_owned)
                .unwrap_or_else(|| ids.get(2..).unwrap_or_default().join(":"));
        }
        "subEvent" => {
            if key.event.is_empty() && ids.len() > 1 {
                key.event = ids[0].into()
            }
            key.sub = nullable(&chat.sub_event_id)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if ids.len() > 1 {
                        ids[1..].join(":")
                    } else {
                        owner.into()
                    }
                });
        }
        "event" if key.event.is_empty() => key.event = owner.into(),
        _ => {}
    }
    key
}
