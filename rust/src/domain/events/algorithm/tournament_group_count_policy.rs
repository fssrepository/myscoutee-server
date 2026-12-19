// The maximum can require an extra group which the minimum would leave short.
pub fn count_for_incoming(minimum: i32, maximum: i32, incoming: i32, stage: i32) -> i32 {
    let minimum = minimum.max(0);
    let maximum = maximum.max(minimum);
    let capacity = if incoming > 0 && stage > 0 {
        incoming.min(stage)
    } else {
        incoming.max(stage)
    };
    if maximum <= 0 || capacity <= 0 {
        return 0;
    }
    let groups = 1 + (capacity - 1) / maximum;
    if minimum > 0 {
        groups.min((capacity / minimum).max(1))
    } else {
        groups
    }
}
