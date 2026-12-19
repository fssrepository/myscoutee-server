use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::common::bootstrap::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProjectionInput {
    Derived,
    Queues,
}

#[derive(Deserialize, Serialize)]
pub struct ProjectionSignal {
    pub producer: String,
    pub revisions: BTreeMap<ProjectionInput, i64>,
}

// Receiving an older delivery after a timeout must not roll back a newer revision.
pub async fn signal_projection_inputs(
    db: &Database,
    signal: &ProjectionSignal,
) -> Result<(), Error> {
    if !matches!(
        signal.producer.as_str(),
        "affinity" | "events" | "notifications"
    ) || signal.revisions.is_empty()
    {
        return Err("invalid projection signal".into());
    }
    let mut fields = Document::new();
    for (input, revision) in &signal.revisions {
        if *revision < 1 {
            return Err("invalid projection revision".into());
        }
        let key = match input {
            ProjectionInput::Derived => "derivedRevision",
            ProjectionInput::Queues => "queuesRevision",
        };
        fields.insert(key, *revision);
    }
    db.collection::<Document>("adminWorkerSignals")
        .update_one(doc! {"_id":&signal.producer}, doc! {"$max":fields})
        .upsert(true)
        .await?;
    Ok(())
}
