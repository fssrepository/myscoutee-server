use mongodb::bson::{Bson, Document, doc};
use myscoutee_base::domain::accounts::count;

fn text<'a>(stage: &'a Document, key: &str) -> &'a str {
    stage.get_str(key).unwrap_or_default().trim()
}

pub fn has_leaderboard(stage: &Document) -> bool {
    let mode = text(stage, "tournamentLeaderboardType");
    mode.eq_ignore_ascii_case("score") || mode.eq_ignore_ascii_case("fifa")
}

pub fn is_tournament_stage(stage: &Document) -> bool {
    stage.get_bool("optional") != Ok(true)
        && (has_leaderboard(stage)
            || count(stage, "tournamentGroupCapacityMin") > 0
            || count(stage, "tournamentGroupCapacityMax") > 0)
}

pub fn stage_status(stage: &Document) -> &'static str {
    match text(stage, "stageStatus").to_ascii_uppercase().as_str() {
        "RS" => "RS",
        "SR" => "SR",
        "F" => "F",
        "S" => "S",
        "E" => "E",
        _ => "A",
    }
}

pub fn tournament_current_stage(items: &[Bson]) -> Option<Document> {
    let mut current = None;
    let mut total = 0;
    for stage in items
        .iter()
        .filter_map(Bson::as_document)
        .filter(|s| is_tournament_stage(s))
    {
        total += 1;
        if current.is_none_or(|(s, _)| stage_status(s) == "F") {
            current = Some((stage, total))
        }
    }
    current.map(|(stage,index)| doc!{"id":text(stage,"id"),"name":text(stage,"name"),"stageNumber":index,"totalStages":total,"status":stage_status(stage)})
}
