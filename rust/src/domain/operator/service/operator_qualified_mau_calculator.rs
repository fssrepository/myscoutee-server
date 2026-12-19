use super::super::repository::mongo_qualified_mau_evidence;
use mongodb::Database;
use myscoutee_base::common::{bootstrap::Error, iso, parse_exact_instant};
use ring::digest::{Context, SHA256};
use std::collections::{BTreeMap, HashSet};
use time::{Date, Duration, Month, OffsetDateTime};

#[derive(serde::Serialize)]
pub struct Snapshot {
    pub period: String,
    pub window_start: String,
    pub window_end: String,
    pub qualified_mau_count: i64,
    pub action_count: i64,
    pub action_counts: BTreeMap<String, i64>,
    pub commitment_hash: String,
    #[serde(skip)]
    pub qualified_user_ids: Vec<String>,
}

fn framed(digest: &mut Context, fields: &[&str]) {
    for field in fields {
        digest.update(&(field.len() as u32).to_be_bytes());
        digest.update(field.as_bytes());
    }
}

pub(super) fn finish_hex(digest: Context) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in digest.finish().as_ref() {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    hex
}

struct User {
    id: String,
    count: i64,
    days: HashSet<Date>,
    counts: BTreeMap<String, i64>,
    digest: Context,
}
impl User {
    fn new(id: &str) -> Self {
        let mut digest = Context::new(&SHA256);
        framed(
            &mut digest,
            &["myscoutee-qmau-private-user-evidence-v1", id],
        );
        Self {
            id: id.into(),
            count: 0,
            days: HashSet::new(),
            counts: BTreeMap::new(),
            digest,
        }
    }
    fn finish(self, result: &mut Snapshot, aggregate: &mut Context, include_users: bool) {
        if self.count < 2 || self.days.len() < 2 {
            return;
        }
        result.qualified_mau_count += 1;
        result.action_count += self.count;
        for (k, n) in self.counts {
            *result.action_counts.entry(k).or_default() += n;
        }
        framed(
            aggregate,
            &[
                &self.id,
                &finish_hex(self.digest),
                &self.count.to_string(),
                &self.days.len().to_string(),
            ],
        );
        if include_users {
            result.qualified_user_ids.push(self.id);
        }
    }
}

pub fn period_end(period: &str) -> Result<OffsetDateTime, Error> {
    let first = parse_exact_instant(&format!("{period}-01T00:00:00Z")).ok_or("period")?;
    let month = first.month().next();
    let year = first.year() + i32::from(month == Month::January);
    Ok(Date::from_calendar_date(year, month, 1)?
        .midnight()
        .assume_utc())
}

pub async fn calculate(
    db: &Database,
    period: &str,
    include_users: bool,
) -> Result<Snapshot, Error> {
    let end = period_end(period)?;
    let start = end - Duration::days(30);
    let mut result = Snapshot {
        period: period.into(),
        window_start: iso(start),
        window_end: iso(end),
        qualified_mau_count: 0,
        action_count: 0,
        action_counts: BTreeMap::new(),
        commitment_hash: String::new(),
        qualified_user_ids: Vec::new(),
    };
    let mut aggregate = Context::new(&SHA256);
    framed(
        &mut aggregate,
        &[
            "myscoutee-qmau-private-evidence-v1",
            "qmau-v1",
            period,
            &result.window_start,
            &result.window_end,
        ],
    );
    let mut current: Option<User> = None;
    let window = (result.window_start.clone(), result.window_end.clone());
    mongo_qualified_mau_evidence::read(db, &window.0, &window.1, |row| {
        let id = row.user_id.as_deref().unwrap_or("").trim();
        let source = row.source_id.as_deref().unwrap_or("").trim();
        let at = parse_exact_instant(row.occurred_at.as_deref().unwrap_or("").trim())
            .ok_or("qmau timestamp")?;
        if id.is_empty() || source.is_empty() || at < start || at >= end {
            return Err("invalid qmau evidence".into());
        }
        if current.as_ref().is_none_or(|u| u.id != id) {
            if let Some(user) = current.replace(User::new(id)) {
                user.finish(&mut result, &mut aggregate, include_users);
            }
        }
        let user = current.as_mut().unwrap();
        user.days.insert(at.date());
        user.count += 1;
        *user.counts.entry(row.action_type.clone()).or_default() += 1;
        framed(&mut user.digest, &[&row.action_type, &iso(at), source]);
        Ok(())
    })
    .await?;
    if let Some(user) = current {
        user.finish(&mut result, &mut aggregate, include_users);
    }
    framed(
        &mut aggregate,
        &[
            &result.qualified_mau_count.to_string(),
            &result.action_count.to_string(),
        ],
    );
    result.commitment_hash = format!("sha256:{}", finish_hex(aggregate));
    Ok(result)
}
