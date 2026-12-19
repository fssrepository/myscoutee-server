use super::super::dto::navigator_contacts_dtos::NavigatorContact;
use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{self, Bson, Document, doc},
    error::Result,
    options::ReturnDocument,
};
pub fn saved_contacts<'a>(
    db: &'a Database,
    actor: &'a str,
    targets: &'a [&'a str],
) -> BoxFuture<'a, Result<bool>> {
    Box::pin(async move {
        Ok(db
            .collection::<Document>("navigatorContacts")
            .count_documents(doc! {"userId":actor,"contacts.userId":{"$all":targets.to_vec()}})
            .limit(1)
            .await?
            > 0)
    })
}

pub async fn saved_candidate_ids(db: &Database, actor: &str) -> Result<Vec<String>> {
    let profile = db
        .collection::<Document>("navigatorContacts")
        .find_one(doc! {"userId":actor})
        .projection(doc! {"contacts.userId":1,"contacts.id":1})
        .await?;
    let contacts = profile
        .as_ref()
        .and_then(|row| row.get_array("contacts").ok());
    Ok(contacts
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let c = row.as_document()?;
            ["userId", "id"]
                .into_iter()
                .filter_map(|k| c.get_str(k).ok())
                .map(str::trim)
                .find(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect())
}

fn contacts(row: Option<Document>) -> Result<Vec<NavigatorContact>> {
    let Some(Bson::Array(items)) = row.and_then(|mut row| row.remove("contacts")) else {
        return Ok(Vec::new());
    };
    items
        .into_iter()
        .filter(|v| v.as_document().is_some())
        .map(|v| Ok(bson::from_bson(v)?))
        .collect()
}
pub async fn load_contacts(db: &Database, actor: &str) -> Result<Vec<NavigatorContact>> {
    contacts(
        db.collection::<Document>("navigatorContacts")
            .find_one(doc! {"userId":actor})
            .await?,
    )
}
pub async fn update_contacts(
    db: &Database,
    actor: &str,
    items: &[NavigatorContact],
    remove: Option<&str>,
    now: &str,
) -> Result<Vec<NavigatorContact>> {
    let update = if let Some(id) = remove {
        doc! {"$pull":{"contacts":{"id":id}},"$set":{"updatedAtIso":now}}
    } else {
        doc! {"$set":{"contacts":bson::to_bson(items)?,"updatedAtIso":now}}
    };
    let row = db
        .collection::<Document>("navigatorContacts")
        .find_one_and_update(doc! {"userId":actor}, update)
        .upsert(remove.is_none())
        .return_document(ReturnDocument::After)
        .await?;
    if row.is_none() {
        return Ok(Vec::new());
    }
    let result = contacts(row)?;
    update_contacts_count(db, actor, result.len(), None).await?;
    Ok(result)
}
pub(super) async fn update_contacts_count(
    db: &Database,
    actor: &str,
    n: usize,
    receipt: Option<(&str, i64)>,
) -> Result<()> {
    let mut q = doc! {"userId":actor};
    let mut set = doc! {"activities":{"$mergeObjects":[{"$ifNull":["$activities",{}]},{"contacts":n as i32}]}};
    if let Some((key, version)) = receipt {
        let field = format!("contactPermissionContactVersions.{key}");
        q.insert(
            "$expr",
            super::contact_chat_access_operations::newer(&field, version),
        );
        set.insert(field, version);
    }
    db.collection::<Document>("users")
        .update_one(q, vec![doc! {"$set":set}])
        .await?;
    Ok(())
}
