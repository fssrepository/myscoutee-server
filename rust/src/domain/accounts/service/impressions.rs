use super::home_user_profile::{rows, text};
use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{Document, doc},
};
use myscoutee_base::{
    common::sortable_date,
    domain::accounts::{count, profile_strings},
};
use serde_json::{Value, json};

struct Definition {
    id: &'static str,
    label: &'static str,
    aliases: &'static [&'static str],
}
const TRAITS: [Definition; 8] = [
    Definition {
        id: "social-charmer",
        label: "Social Charmer",
        aliases: &["social charmer", "the social charmer"],
    },
    Definition {
        id: "deep-thinker",
        label: "Deep Thinker",
        aliases: &["deep thinker", "the deep thinker"],
    },
    Definition {
        id: "adventurer",
        label: "Adventurer",
        aliases: &["adventurer", "the adventurer"],
    },
    Definition {
        id: "reliable-one",
        label: "Reliable One",
        aliases: &[
            "reliable one",
            "the reliable one",
            "megbízható",
            "megbizhato",
        ],
    },
    Definition {
        id: "creative-soul",
        label: "Creative Soul",
        aliases: &["creative soul", "the creative soul", "kreatív", "kreativ"],
    },
    Definition {
        id: "empath",
        label: "Empath",
        aliases: &["empath", "the empath", "empatikus"],
    },
    Definition {
        id: "ambitious-go-getter",
        label: "Ambitious Go-Getter",
        aliases: &[
            "ambitious go-getter",
            "ambitious go getter",
            "the ambitious go-getter",
        ],
    },
    Definition {
        id: "playful-spirit",
        label: "Playful Spirit",
        aliases: &["playful spirit", "the playful spirit"],
    },
];
pub(super) fn trait_filter_key(token: &str) -> String {
    let key = token.trim().to_lowercase();
    resolve(&key, &key)
        .map(|i| TRAITS[i].id.to_owned())
        .unwrap_or(key)
}

fn resolve(id: &str, label: &str) -> Option<usize> {
    if let Some(i) = TRAITS.iter().position(|d| d.id.eq_ignore_ascii_case(id)) {
        return Some(i);
    }
    let token = label.trim().to_lowercase();
    let mut suffix = token.as_str();
    loop {
        if let Some(i) = TRAITS
            .iter()
            .position(|d| d.id == suffix || d.aliases.contains(&suffix))
        {
            return Some(i);
        }
        let Some((_, rest)) = suffix.split_once(' ') else {
            break;
        };
        suffix = rest.trim_start();
    }
    match token.as_str() {
        "communication" => Some(0),
        "coordination" => Some(3),
        "host vibe" => Some(0),
        "host reliability" => Some(3),
        "host consistency" => Some(3),
        "host quality" => Some(6),
        "host organization" => Some(3),
        "host communication" => Some(0),
        "host planning" => Some(6),
        "attendee teamwork" => Some(5),
        "attendee reliability" => Some(3),
        "attendee neutrality" => Some(1),
        "attendee fit" => Some(2),
        "attendee trust" => Some(5),
        "attendee compatibility" => Some(0),
        "attendee risk" => Some(6),
        "attendee role-fit" => Some(1),
        _ => None,
    }
}

#[derive(Default)]
struct Score {
    index: usize,
    weight: i64,
    evidence: i64,
    percent: i64,
    last: String,
}
#[derive(Default)]
struct Scores([Score; TRAITS.len()]);
impl Scores {
    fn add(&mut self, i: usize, weight: i64, evidence: i64, date: &str) {
        let t = &mut self.0[i];
        t.index = i;
        t.weight += weight;
        t.evidence += evidence;
        if !date.is_empty() && (t.last.is_empty() || sortable_date(date) >= sortable_date(&t.last))
        {
            t.last = date.into()
        }
    }
    fn seed(&mut self, u: &Document, section: &Document) -> bool {
        let mut seeded = false;
        for row in rows(section, "personalityTraits") {
            if let Some(i) = resolve(text(row, "id"), text(row, "label")) {
                self.add(
                    i,
                    count(row, "percent").max(1),
                    count(row, "evidenceCount"),
                    text(row, "lastRatedAtIso"),
                );
                seeded = true;
            }
        }
        if seeded {
            return true;
        }
        for badge in profile_strings(section, "personalityBadges") {
            let (label, weight) = if let Some(part) = badge.strip_suffix('%') {
                let n = part
                    .bytes()
                    .rev()
                    .take(3)
                    .take_while(u8::is_ascii_digit)
                    .count();
                if n == 0 {
                    (badge.as_str(), 1)
                } else {
                    let (name, p) = part.split_at(part.len() - n);
                    (name, p.parse::<i64>().unwrap_or(1).max(1))
                }
            } else {
                (badge.as_str(), 1)
            };
            if let Some(i) = resolve("", label) {
                self.add(i, weight, 0, "");
                seeded = true
            }
        }
        if seeded {
            return true;
        }
        let size = TRAITS.len();
        let dominant = resolve("", text(u, "traitLabel")).unwrap_or_else(|| {
            // Java Objects.hash(userId) uses the string's UTF-16 code units.
            let h = myscoutee_base::common::util::java_string_hash(text(u, "userId"));
            h.wrapping_add(31).rem_euclid(size as i32) as usize
        });
        for i in 0..size {
            self.add(i, 1, 0, "")
        }
        self.add(dominant, 48, 0, "");
        self.add((dominant + 2) % size, 20, 0, "");
        self.add((dominant + 5) % size, 12, 0, "");
        false
    }
    fn merge(&mut self, answer: &Document) -> bool {
        let mut seen = [false; TRAITS.len()];
        let mut signal =
            !text(answer, "primaryValue").is_empty() || !text(answer, "secondaryValue").is_empty();
        for key in ["personalityTraitIds", "tags"] {
            for v in profile_strings(answer, key) {
                signal = true;
                if let Some(i) = resolve(&v, &v)
                    && !seen[i]
                {
                    self.add(i, 18, 1, text(answer, "submittedAtIso"));
                    seen[i] = true
                }
            }
        }
        signal
    }
    fn project(self, out: &mut Value) {
        let mut ordered: Vec<_> = self.0.into_iter().filter(|t| t.weight > 0).collect();
        let total: i64 = ordered.iter().map(|t| t.weight).sum();
        ordered.sort_by_key(|t| (-t.weight, -t.evidence, TRAITS[t.index].label));
        let mut remaining = 100;
        for t in &mut ordered {
            t.percent = (t.weight * 100 + total / 2) / total;
            remaining -= t.percent
        }
        ordered[0].percent = (ordered[0].percent + remaining).max(0);
        out["personalityTraits"]=Value::Array(ordered.iter().map(|t|{
 let d=&TRAITS[t.index];
 json!({"id":d.id,"label":d.label,"percent":t.percent,"evidenceCount":t.evidence,"lastRatedAtIso":t.last})
 }).collect());
        ordered.sort_by_key(|t| -t.percent);
        out["personalityBadges"] = Value::Array(
            ordered
                .iter()
                .take(3)
                .map(|t| format!("{} {}%", TRAITS[t.index].label, t.percent).into())
                .collect(),
        );
    }
}

pub(super) async fn impressions(db: &Database, u: &Document) -> mongodb::error::Result<Value> {
    let answers: Vec<Document> = db
        .collection("feedbackAnswers")
        .find(doc! {"targetUserId":text(u,"userId")})
        .sort(doc! {"submittedAtIso":-1})
        .await?
        .try_collect()
        .await?;
    let empty = Document::new();
    let a = u.get_document("activities").unwrap_or(&empty);
    let feedback = a.get_document("feedbackCounts").unwrap_or(&empty);
    let host = count(a, "events") + count(a, "hosting") > 0;
    let member = ["chats", "invitations", "tickets", "feedback"]
        .iter()
        .any(|k| count(a, k) > 0)
        || ["pending", "feedbacked", "removed"]
            .iter()
            .any(|k| count(feedback, k) > 0);
    let mut result = json!({"host":null,"member":null});
    for (section, kind, active) in [("host", "event", host), ("member", "attendee", member)] {
        let stored = u
            .get_document("impressions")
            .and_then(|d| d.get_document(section))
            .ok();
        let row = stored.unwrap_or(&empty);
        let mut scores = Scores::default();
        let mut show = scores.seed(u, row) || active;
        let mut out = json!({"unreadCount":row.get("unreadCount")});
        if stored.is_none() {
            out["unreadCount"] = 0.into()
        }
        for k in [
            "peopleMet",
            "totalEvents",
            "repeatCount",
            "noShowCount",
            "averageRating",
        ] {
            out[k] = json!(row.get(k));
            show |= out[k].as_f64().unwrap_or(0.0) > 0.0;
        }
        for k in ["vibeBadges", "categoryBadges", "personalityBadges"] {
            let v = profile_strings(row, k);
            show |= !v.is_empty();
            out[k] = json!(v)
        }
        for answer in &answers {
            if text(answer, "kind").eq_ignore_ascii_case(kind) {
                show |= scores.merge(answer)
            }
        }
        if show {
            scores.project(&mut out);
            result[section] = out
        }
    }
    Ok(result)
}
pub(super) fn stored_impressions(u: &Document) -> mongodb::error::Result<mongodb::bson::Bson> {
    use mongodb::bson::Bson;
    let Ok(raw) = u.get_document("impressions") else {
        return Ok(Bson::Null);
    };
    let mut value = Document::new();
    for role in ["host", "member"] {
        let Ok(s) = raw.get_document(role) else {
            continue;
        };
        let mut out = Document::new();
        for key in [
            "unreadCount",
            "peopleMet",
            "totalEvents",
            "repeatCount",
            "noShowCount",
        ] {
            if let Some(n) = s
                .get(key)
                .and_then(|v| v.as_i32().or_else(|| v.as_i64().map(|n| n as i32)))
            {
                out.insert(key, n);
            }
        }
        if let Some(n) = s.get("averageRating").and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_i64().map(|v| v as f64))
                .or_else(|| v.as_i32().map(f64::from))
        }) {
            out.insert("averageRating", n);
        }
        for key in ["vibeBadges", "personalityBadges", "categoryBadges"] {
            out.insert(key, profile_strings(s, key));
        }
        let mut traits = Vec::new();
        for row in rows(s, "personalityTraits") {
            let mut id = text(row, "id");
            let mut label = text(row, "label");
            if let Some(i) = resolve(id, label) {
                id = TRAITS[i].id;
                label = TRAITS[i].label
            }
            if !id.is_empty() && !label.is_empty() {
                traits.push(doc!{"id":id,"label":label,"percent":count(row,"percent") as i32,"evidenceCount":count(row,"evidenceCount") as i32,"lastRatedAtIso":text(row,"lastRatedAtIso")})
            }
        }
        out.insert("personalityTraits", traits);
        value.insert(role, out);
    }
    Ok(Bson::Document(value))
}
