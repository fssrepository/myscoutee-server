package algorithm

// CountForIncoming caps the incoming field at the stage capacity and respects
// the minimum group size even when an extra group would otherwise be needed.
func CountForIncoming(minimum, maximum, incoming, stage int32) int32 {
	minimum = max(minimum, 0)
	maximum = max(maximum, minimum)
	capacity := max(incoming, stage)
	if incoming > 0 && stage > 0 {
		capacity = min(incoming, stage)
	}
	if maximum <= 0 || capacity <= 0 {
		return 0
	}
	groups := 1 + (capacity-1)/maximum
	if minimum > 0 {
		groups = min(groups, max(1, capacity/minimum))
	}
	return groups
}
