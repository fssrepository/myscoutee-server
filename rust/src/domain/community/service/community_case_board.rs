use super::{
    case_participants::membership, community_access::document_id,
    community_case_counter_work::text, community_case_items::documents,
};
use crate::domain::community::dto::case_details::Command;
use axum::http::StatusCode;
use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::{common::parse_exact_instant, domain::accounts::profile_strings};
use std::collections::{HashMap, HashSet};
const BAD: StatusCode = StatusCode::BAD_REQUEST;

pub(super) fn apply(row: &mut Document, actor: &str, q: &Command) -> Result<(), StatusCode> {
    if text(row, "ownerAccountId") != actor {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut tasks = documents(row, "boardTasks").cloned().collect::<Vec<_>>();
    if q.action == "delete-board-task" {
        let task = tasks
            .iter_mut()
            .find(|t| Some(document_id(t).as_str()) == q.task_id.as_deref())
            .ok_or(StatusCode::NOT_FOUND)?;
        task.insert("status", "deleted");
        row.insert("boardTasks", tasks);
        return Ok(());
    }
    if !matches!(text(row, "status"), "open" | "in-progress") {
        return Err(StatusCode::CONFLICT);
    }
    let t = q.task.as_ref().ok_or(BAD)?;
    let offers = t.offer_ids.as_deref().unwrap_or_default();
    if t.id.trim().is_empty()
        || t.id.encode_utf16().count() > 100
        || t.title.trim().is_empty()
        || t.title.encode_utf16().count() > 120
        || t.description.encode_utf16().count() > 4000
        || !matches!(
            t.status.as_str(),
            "todo" | "in-progress" | "done" | "deleted"
        )
        || t.assignee_account_ids.len() > 100
        || t.depends_on_ids.len() > 200
        || offers.len() > 100
    {
        return Err(BAD);
    }
    let mut accepted = documents(row, "offers")
        .filter(|o| text(o, "status") == "accepted")
        .map(document_id)
        .collect::<HashSet<_>>();
    if offers.iter().any(|id| !accepted.remove(id)) {
        return Err(BAD);
    }
    let old = tasks
        .iter()
        .find(|v| document_id(v) == t.id)
        .map(|v| profile_strings(v, "assigneeAccountIds"))
        .unwrap_or_default();
    if t.assignee_account_ids
        .iter()
        .any(|id| membership(row, id).0 != Some("accepted") && !old.contains(id))
    {
        return Err(BAD);
    }
    let start = t
        .start_at_iso
        .as_deref()
        .map(|s| parse_exact_instant(s).ok_or(BAD))
        .transpose()?;
    if let Some(end) = t.end_at_iso.as_deref() {
        if parse_exact_instant(end).ok_or(BAD)? <= start.ok_or(BAD)? {
            return Err(BAD);
        }
    }
    tasks.retain(|v| document_id(v) != t.id);
    tasks.push(doc!{"_id":&t.id,"title":&t.title,"description":&t.description,"status":&t.status,
  "assigneeAccountIds":&t.assignee_account_ids,"dependsOnIds":&t.depends_on_ids,"offerIds":offers.to_vec(),
  "startAtIso":t.start_at_iso.as_deref(),"endAtIso":t.end_at_iso.as_deref()});
    if !valid_graph(&tasks) {
        return Err(BAD);
    }
    row.insert("boardTasks", tasks);
    Ok(())
}

fn valid_graph(tasks: &[Document]) -> bool {
    if tasks.len() > 200 {
        return false;
    }
    let dependencies = tasks
        .iter()
        .map(|t| {
            let deps = t
                .get_array("dependsOnIds")
                .into_iter()
                .flatten()
                .filter_map(Bson::as_str)
                .collect::<Vec<_>>();
            (document_id(t), deps)
        })
        .collect::<HashMap<_, _>>();
    fn visit<'a>(
        id: &'a str,
        deps: &'a HashMap<String, Vec<&'a str>>,
        seen: &mut HashSet<&'a str>,
        done: &mut HashSet<&'a str>,
    ) -> bool {
        if done.contains(id) {
            return true;
        }
        let Some(links) = deps.get(id) else {
            return false;
        };
        if !seen.insert(id) || links.iter().any(|v| !visit(v, deps, seen, done)) {
            return false;
        }
        done.insert(id);
        true
    }
    let (mut seen, mut done) = (HashSet::new(), HashSet::new());
    dependencies
        .keys()
        .all(|id| visit(id, &dependencies, &mut seen, &mut done))
}
