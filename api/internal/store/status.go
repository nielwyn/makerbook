package store

// orderTransitions is the C1 OrderStatus::can_transition_to table.
var orderTransitions = map[string][]string{
	"pending_new":      {"new", "partially_filled", "filled", "canceled", "rejected", "expired"},
	"new":              {"partially_filled", "filled", "canceled", "expired"},
	"partially_filled": {"partially_filled", "filled", "canceled", "expired"},
}

// CanTransition reports whether order status from may move to to (C1). Unlisted pairs are forbidden.
func CanTransition(from, to string) bool {
	for _, s := range orderTransitions[from] {
		if s == to {
			return true
		}
	}
	return false
}

// IsOpenStatus reports whether an order status is open (pending_new, new, partially_filled).
func IsOpenStatus(status string) bool {
	_, ok := orderTransitions[status]
	return ok
}

// CanReopen reports whether a written-off order (rejected or expired) may move to to because
// the engine reports it reappeared on the exchange (C1 reopen, approved 2026-12-20).
// filled and canceled stay final.
func CanReopen(from, to string) bool {
	if from != "rejected" && from != "expired" {
		return false
	}
	return to == "new" || to == "partially_filled" || to == "filled"
}

// shouldApplyOrder is the C4 rule 5 order upsert test (plus the C1 reopen exception).
func shouldApplyOrder(storedStatus string, storedUpdatedMs int64, newStatus string, newUpdatedMs int64) bool {
	if CanTransition(storedStatus, newStatus) || CanReopen(storedStatus, newStatus) {
		return true
	}
	return storedStatus == newStatus && newUpdatedMs >= storedUpdatedMs
}
