use crate::common::util::topic::normalize_topic as normalize;
use crate::domain::platform::service::job_group_scope::job_group;
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Bson, Document, doc},
};
use std::collections::{HashMap, HashSet};
fn hash_text(v: &str) -> i64 {
    v.encode_utf16()
        .fold(0, |h, c| (h * 31 + i64::from(c)) % 104729)
}
#[derive(Default)]
struct Tokens(HashSet<String>);
impl Tokens {
    fn add(&mut self, k: &str, v: &str) {
        let normalized = normalize(v);
        if !normalized.is_empty() {
            self.0.insert(format!("{}:{normalized}", k.trim()));
        }
    }
    fn list(&mut self, k: &str, d: &Document, key: &str) {
        for v in d
            .get_array(key)
            .into_iter()
            .flatten()
            .filter_map(Bson::as_str)
        {
            self.add(k, v)
        }
    }
    fn words(&mut self, k: &str, v: &str) {
        for s in normalize(v).split_ascii_whitespace() {
            if s.encode_utf16().count() >= 3 {
                self.add(k, s)
            }
        }
    }
    fn score(&self) -> f64 {
        self.0.iter().map(|s| hash_text(s) % 997 + 1).sum::<i64>() as f64
    }
}
pub(super) fn text<'a>(d: &'a Document, k: &str) -> &'a str {
    d.get_str(k).unwrap_or_default().trim()
}
pub(super) fn rows<'a>(d: &'a Document, k: &str) -> impl Iterator<Item = &'a Document> {
    d.get_array(k)
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
}
pub(super) fn number(d: &Document, k: &str, fallback: f64) -> f64 {
    match d.get(k) {
        Some(Bson::Int32(n)) => f64::from(*n),
        Some(Bson::Int64(n)) => *n as f64,
        Some(Bson::Double(n)) if n.is_finite() => *n,
        _ => fallback,
    }
}
fn user_tokens(u: &Document) -> (Tokens, Tokens) {
    let mut profile = Tokens::default();
    let mut details = Tokens::default();
    for (key, label) in [
        ("city", "city"),
        ("physique", "physique"),
        ("horoscope", "horoscope"),
        ("gender", "gender"),
        ("hostTier", "host-tier"),
        ("traitLabel", "trait"),
    ] {
        profile.add(&format!("user:{label}"), text(u, key))
    }
    profile.list("user:language", u, "languages");
    profile.words("user:headline", text(u, "headline"));
    profile.words("user:about", text(u, "about"));
    let id = normalize(text(u, "userId"));
    if !id.is_empty() {
        profile
            .0
            .insert(format!("user:id-bucket:{}", hash_text(&id) % 37));
    }
    for group in rows(u, "profileDetails") {
        for row in rows(group, "rows") {
            let label = text(row, "labelKey");
            if !label.is_empty() {
                details.add(label, text(row, "value"));
                details.list(&format!("{label}:option"), row, "options")
            }
        }
    }
    (profile, details)
}

fn experience_tokens(d: &Document) -> Tokens {
    let mut out = Tokens::default();
    for row in rows(d, "entries") {
        let kind = text(row, "type").to_lowercase();
        let title = format!("{kind}.title");
        let (a, b) = match kind.as_str() {
            "workspace" => ("workplace", "profession"),
            "school" => ("school", "education"),
            _ => (&*kind, &*title),
        };
        out.add(&format!("profile.experience.{a}"), text(row, "org"));
        out.add(&format!("profile.experience.{b}"), text(row, "title"));
        out.add("profile.experience.city", text(row, "city"));
        out.words("profile.experience.description", text(row, "description"));
    }
    out
}

pub(super) struct Multipliers<'a>(pub(super) &'a Document);
impl Multipliers<'_> {
    pub(super) fn get(&self, key: &str, fallback: f64) -> f64 {
        self.0
            .get_document(key)
            .map(|d| number(d, "multiplier", fallback))
            .unwrap_or(fallback)
            .max(0.0)
    }
    fn impressions(&self, value: &Document) -> (Tokens, f64) {
        let mut out = Tokens::default();
        let mut score = 0.0;
        for role in ["host", "member"] {
            let Ok(section) = value.get_document(role) else {
                continue;
            };
            for kind in ["vibe", "personality", "category"] {
                out.list(
                    &format!("impression:{role}:{kind}"),
                    section,
                    &format!("{kind}Badges"),
                )
            }
            score += (number(section, "averageRating", 0.0).clamp(0.0, 10.0) * 100.0).round()
                * self.get("impressionAverageRating", 29.0);
            score +=
                number(section, "peopleMet", 0.0).max(0.0) * self.get("impressionPeopleMet", 43.0);
            score += number(section, "totalEvents", 0.0).max(0.0)
                * self.get("impressionTotalEvents", 37.0);
            score += number(section, "repeatCount", 0.0).max(0.0)
                * self.get("impressionRepeatCount", 53.0);
            for row in rows(section, "personalityTraits") {
                let id = text(row, "id");
                out.add(
                    &format!("impression:{role}:trait"),
                    if id.is_empty() {
                        text(row, "label")
                    } else {
                        id
                    },
                );
                score += number(row, "percent", 0.0).max(0.0)
                    * self.get("impressionTraitPercent", 7.0)
                    + number(row, "evidenceCount", 0.0).max(0.0)
                        * self.get("impressionTraitEvidenceCount", 23.0)
            }
        }
        (out, score)
    }
}
async fn active_scoring_config(
    db: &Database,
    u: &Document,
    projection: Document,
) -> mongodb::error::Result<Document> {
    let key = job_group(db, u).await?.unwrap_or("default");
    scoring_config_for_key(db, key, projection).await
}

pub(super) async fn scoring_config_for_key(
    db: &Database,
    key: &str,
    projection: Document,
) -> mongodb::error::Result<Document> {
    Ok(db
        .collection::<Document>("affinityConfigs")
        .find_one(doc! {"active":true,"key":key})
        .projection(projection)
        .sort(doc! {"version":-1})
        .await?
        .unwrap_or_default())
}

pub async fn absolute_user(db: &Database, u: &Document) -> mongodb::error::Result<f64> {
    let empty = Document::new();
    let cfg = active_scoring_config(db, u, doc! {"absolute.user":1}).await?;
    let m = Multipliers(
        cfg.get_document("absolute")
            .and_then(|d| d.get_document("user"))
            .unwrap_or(&empty),
    );
    let experience = db
        .collection::<Document>("userExperienceProfiles")
        .find_one(doc! {"userId":u.get("userId")})
        .await?
        .unwrap_or_default();
    Ok(user_affinity(u, &experience, &m))
}
fn user_affinity(u: &Document, experience: &Document, m: &Multipliers<'_>) -> f64 {
    let empty = Document::new();
    let (profile, details) = user_tokens(u);
    let (impressions, bonus) = m.impressions(u.get_document("impressions").unwrap_or(&empty));
    let height = text(u, "height")
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse::<i32>()
        .unwrap_or(170)
        .clamp(40, 250);
    let score = profile.score() * m.get("profileTokens", 97.0)
        + details.score() * m.get("profileDetailTokens", 97.0)
        + experience_tokens(experience).score() * m.get("experienceTokens", 97.0)
        + impressions.score() * m.get("impressionTokens", 97.0)
        + number(u, "age", 30.0).floor().max(18.0) * m.get("age", 17.0)
        + f64::from(height) * m.get("height", 11.0)
        + number(u, "completion", 0.0).max(0.0) * m.get("completion", 13.0)
        + bonus;
    score.max(0.0)
}

fn freshness(times: &[&str]) -> f64 {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    times
        .iter()
        .find_map(|s| OffsetDateTime::parse(s.trim(), &Rfc3339).ok())
        .map(|ts| (100 - (OffsetDateTime::now_utc() - ts).whole_days().abs()).max(0) as f64)
        .unwrap_or_default()
}

fn host_confidence(owner: &Document) -> f64 {
    let Ok(host) = owner
        .get_document("impressions")
        .and_then(|v| v.get_document("host"))
    else {
        return 0.;
    };
    let mut score = (number(host, "averageRating", 0.).clamp(0., 10.) * 100.).round();
    for (key, weight) in [
        ("peopleMet", 10.),
        ("totalEvents", 15.),
        ("repeatCount", 20.),
    ] {
        score += number(host, key, 0.).floor().max(0.) * weight;
    }
    for item in rows(host, "personalityTraits") {
        score += number(item, "evidenceCount", 0.).floor().max(0.) * 5.;
    }
    score
}

pub async fn asset_scores(
    db: &Database,
    asset: &Document,
    owner: Option<&Document>,
) -> mongodb::error::Result<(f64, f64)> {
    let Some(owner) = owner else {
        return Ok((0., 0.));
    };
    let cfg = active_scoring_config(db, owner, doc! {"absolute.asset":1,"boost.asset":1}).await?;
    Ok(score_asset(&cfg, asset, Some(owner)))
}
pub(super) fn score_asset(
    cfg: &Document,
    asset: &Document,
    owner: Option<&Document>,
) -> (f64, f64) {
    score_asset_owner(
        cfg,
        asset,
        owner.map_or(0., |p| number(p, "affinity", 0.)),
        owner.map_or(0., host_confidence),
    )
}
pub(super) fn score_asset_owner(
    cfg: &Document,
    asset: &Document,
    owner_score: f64,
    confidence: f64,
) -> (f64, f64) {
    let empty = Document::new();
    let settings = |key: &str| {
        Multipliers(
            cfg.get_document(key)
                .and_then(|c| c.get_document("asset"))
                .unwrap_or(&empty),
        )
    };
    let absolute = settings("absolute");
    let boost = settings("boost");
    let mut tokens = Tokens::default();
    for key in [
        "type",
        "title",
        "subtitle",
        "category",
        "city",
        "visibility",
    ] {
        tokens.add(&format!("asset:{key}"), text(asset, key));
    }
    tokens.words("asset:details", text(asset, "details"));
    tokens.list("asset:route", asset, "routes");
    for p in rows(asset, "policies") {
        tokens.add("asset:policy:title", text(p, "title"));
        tokens.add("asset:policy:description", text(p, "description"));
        tokens.add(
            "asset:policy:required",
            if p.get_bool("required") == Ok(true) {
                "required"
            } else {
                "optional"
            },
        );
    }
    let affinity = tokens.score() * absolute.get("contentTokens", 83.)
        + owner_score * absolute.get("ownerAffinity", 1.);
    let (mut accepted, mut active) = (0., 0.);
    for req in rows(asset, "requests") {
        match normalize(text(req, "status")).as_str() {
            "d" | "deleted" => continue,
            "accepted" => accepted += 1.,
            _ => {}
        }
        active += 1.;
    }
    let available = (number(asset, "capacityTotal", 0.).floor() - accepted).max(0.);
    let score = available * boost.get("capacityAvailable", 7.)
        + number(asset, "quantity", 0.).floor().max(0.) * boost.get("quantity", 11.)
        + active * boost.get("requestCount", 13.)
        + freshness(&[text(asset, "updatedDate"), text(asset, "createdDate")])
            * boost.get("freshness", 3.)
        + confidence * boost.get("ownerConfidence", 0.25);
    (affinity.max(0.), score.max(0.))
}

pub async fn event_scores(
    db: &Database,
    event: &Document,
    ids: &[String],
) -> mongodb::error::Result<(f64, f64)> {
    let cfg = active_scoring_config(
        db,
        event,
        doc! {"absolute.event":1,"absolute.user":1,"boost.event":1},
    )
    .await?;
    let scores = score_people(db, &cfg, ids, None).await?;
    let unique = myscoutee_base::common::distinct_ids(ids.iter().map(String::as_str));
    Ok(score_event(&cfg, event, &unique, &scores))
}

pub(super) struct ParticipantScore {
    pub(super) affinity: f64,
    pub(super) host: f64,
    pub(super) previous: f64,
}
pub(super) async fn score_people(
    db: &Database,
    cfg: &Document,
    ids: &[String],
    scope: Option<&Document>,
) -> mongodb::error::Result<HashMap<String, ParticipantScore>> {
    let mut scores = HashMap::with_capacity(ids.len());
    let empty = Document::new();
    let rules = cfg.get_document("absolute").unwrap_or(&empty);
    let user = Multipliers(rules.get_document("user").unwrap_or(&empty));

    if !ids.is_empty() || scope.is_some() {
        let filter = scope.map_or_else(
            || doc! {"userId":{"$in":ids}},
            |scope| doc! {"workspaceGroupId":scope},
        );
        let people:Vec<Document>=db.collection::<Document>("users").find(filter).projection(doc!{"affinity":1,"userId":1,"city":1,"physique":1,"horoscope":1,"gender":1,"hostTier":1,"traitLabel":1,"languages":1,"headline":1,"about":1,"profileDetails":1,"age":1,"height":1,"completion":1,"impressions":1}).await?.try_collect().await?;
        if people.is_empty() {
            return Ok(scores);
        }
        let ids: Vec<_> = people.iter().map(|p| text(p, "userId")).collect();
        let mut profiles = db
            .collection::<Document>("userExperienceProfiles")
            .find(doc! {"userId":{"$in":ids}})
            .projection(doc! {"userId":1,"entries":1})
            .await?;
        let mut experiences = HashMap::<String, Document>::new();
        while let Some(p) = profiles.try_next().await? {
            experiences.insert(text(&p, "userId").to_owned(), p);
        }

        for p in &people {
            let id = text(p, "userId");
            if id.is_empty() {
                continue;
            }
            scores.insert(
                id.to_owned(),
                ParticipantScore {
                    affinity: user_affinity(p, experiences.get(id).unwrap_or(&empty), &user),
                    host: host_confidence(p),
                    previous: number(p, "affinity", 0.),
                },
            );
        }
    }
    Ok(scores)
}
pub(super) fn score_event(
    cfg: &Document,
    event: &Document,
    ids: &[String],
    scores: &HashMap<String, ParticipantScore>,
) -> (f64, f64) {
    let empty = Document::new();
    let rules = cfg.get_document("absolute").unwrap_or(&empty);
    let absolute = Multipliers(rules.get_document("event").unwrap_or(&empty));
    let boost = Multipliers(
        cfg.get_document("boost")
            .and_then(|d| d.get_document("event"))
            .unwrap_or(&empty),
    );
    let mut content = Tokens::default();
    for (key, label) in [
        ("title", "title"),
        ("subtitle", "subtitle"),
        ("visibility", "visibility"),
        ("blindMode", "blind-mode"),
        ("location", "location"),
        ("frequency", "frequency"),
        ("creatorCity", "creator-city"),
        ("creatorGender", "creator-gender"),
    ] {
        content.add(&format!("event:{label}"), text(event, key));
    }
    content.list("event:topic", event, "topics");
    for sub in rows(event, "subEvents") {
        content.add("event:sub:name", text(sub, "name"));
        content.add("event:sub:location", text(sub, "location"));
    }
    let (mut affinity_sum, mut affinity_count, mut host_sum, mut host_count) = (0., 0u32, 0., 0u32);
    for p in ids.iter().filter_map(|id| scores.get(id)) {
        let a = p.affinity;
        if a > 0. && a.is_finite() {
            affinity_sum += a;
            affinity_count += 1
        }
        let h = p.host;
        if h > 0. && h.is_finite() {
            host_sum += h;
            host_count += 1
        }
    }
    let affinity = content.score() * absolute.get("contentTokens", 89.)
        + affinity_sum / f64::from(affinity_count.max(1)) * absolute.get("participantAffinity", 1.);
    let accepted = number(event, "acceptedMembers", 0.).floor().max(0.);
    let remaining = (number(event, "capacityTotal", 0.).floor() - accepted).max(0.);
    let score = (number(event, "rating", 0.).clamp(0., 10.) * 100.).round()
        * boost.get("rating", 29.)
        + accepted * boost.get("acceptedMembers", 19.)
        + number(event, "pendingMembers", 0.).floor().max(0.) * boost.get("pendingMembers", 11.)
        + remaining * boost.get("capacityAvailable", 7.)
        + freshness(&[
            text(event, "startAtIso"),
            text(event, "updatedDate"),
            text(event, "createdDate"),
        ]) * boost.get("freshness", 5.)
        + host_sum / f64::from(host_count.max(1)) * boost.get("hostConfidence", 0.25);
    (affinity.max(0.), score.max(0.))
}
