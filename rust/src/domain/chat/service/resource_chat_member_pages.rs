use futures_util::{TryStreamExt, future::BoxFuture};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::domain::chat::{Chat, service::chat_page::MemberPage};
pub const CHANNELS: &[(&str, &str)] = &[
    ("event", "mainEvent"),
    ("subEvent", "optionalSubEvent"),
    ("group", "groupSubEvent"),
    ("service", "serviceEvent"),
    ("groupSupport", "groupSupport"),
    ("cases", "case"),
    ("campaign", "campaign"),
];

pub(super) fn member_owner(c: &Chat) -> &'static str {
    match c.channel_type.trim() {
        "mainEvent" => "event",
        "optionalSubEvent" => "subEvent",
        "groupSubEvent" => "group",
        "campaign" | "case" | "contact" | "serviceEvent" | "groupSupport" | "appSupport"
        | "supportCase" => "",
        _ => match c
            .owner_id
            .split(':')
            .filter(|v| !v.trim().is_empty())
            .count()
        {
            0 => "",
            1 => "event",
            2 => "subEvent",
            _ => "group",
        },
    }
}

pub fn members<'a>(
    db: &'a Database,
    c: &'a Chat,
    status: &'a str,
    offset: u64,
    limit: i64,
) -> BoxFuture<'a, Result<Option<MemberPage>>> {
    Box::pin(async move {
        let (owner, id) = (member_owner(c), c.owner_id.trim());
        if owner.is_empty() || id.is_empty() {
            return Ok(None);
        }
        let members = db.collection::<Document>("activityMembers");
        let criteria = doc! {"ownerType":owner,"ownerId":id,"status":status};
        let mut rows = members
            .find(criteria.clone())
            .sort(doc! {"userId":1})
            .projection(doc! {"userId":1})
            .skip(offset)
            .limit(limit)
            .await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.try_next().await? {
            ids.push(row.get_str("userId").unwrap_or_default().trim().to_owned());
        }
        let total =
            myscoutee_base::common::page_total(&members, criteria, offset, limit, ids.len())
                .await?;
        Ok(Some(MemberPage { ids, total }))
    })
}
