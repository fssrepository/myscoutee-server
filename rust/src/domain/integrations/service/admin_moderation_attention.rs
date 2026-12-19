use futures_util::future::BoxFuture;
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use time::{Date, Duration, OffsetDateTime};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GlobalStatistics {
    generated_at_iso: Option<String>,
    active_profile_genders: Option<BTreeMap<String, i64>>,
    daily_activity: Option<BTreeMap<String, Option<BTreeMap<String, i64>>>>,
}

impl GlobalStatistics {
    fn summary(self, today: Date) -> Value {
        let ready = self.active_profile_genders.is_some();
        let genders = self.active_profile_genders.unwrap_or_default();
        let active: i64 = genders.values().sum();
        let daily = self.daily_activity.unwrap_or_default();
        let (mut week, mut month) = (0i64, 0i64);
        for i in 0..30 {
            let day = (today - Duration::days(i)).to_string();
            let n = daily
                .get(&day)
                .and_then(Option::as_ref)
                .and_then(|d| d.get("registrations"))
                .copied()
                .unwrap_or_default();
            if i < 7 {
                week += n
            }
            month += n;
        }
        json!({"ready":ready,"generatedAtIso":self.generated_at_iso,"activeProfiles":active,"genders":genders,"registrations7Days":week,"registrations30Days":month})
    }
}

pub fn admin_statistics(db: Database) -> BoxFuture<'static, Result<(Value, u64, u64)>> {
    Box::pin(async move {
        let global = db
            .collection::<GlobalStatistics>("adminStats")
            .find_one(doc! {"statsKey":"global"})
            .projection(doc! {"generatedAtIso":1,"activeProfileGenders":1,"dailyActivity":1})
            .await?
            .unwrap_or_default();
        let unresolved = doc! {"resolvedAtIso":{"$in":[null,""]}};
        let reports = db
            .collection::<Document>("userReports")
            .count_documents(unresolved.clone())
            .await?;
        let feedback = db
            .collection::<Document>("userFeedback")
            .count_documents(unresolved)
            .await?;
        Ok((
            global.summary(OffsetDateTime::now_utc().date()),
            reports,
            feedback,
        ))
    })
}
