use crate::common::dto::shared_dtos::SubEventItem;
use mongodb::{
    bson::{self, Document},
    error::Result,
};

pub fn sub_event_item(row: &Document) -> Result<SubEventItem> {
    let mut item: SubEventItem = bson::from_document(row.clone())?;
    item.groups_count = None;
    item.runtime_kind = None;
    item.event_id = None;
    item.groups.get_or_insert_with(Vec::new);
    Ok(item)
}
