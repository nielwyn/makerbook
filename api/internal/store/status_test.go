package store

import "testing"

func TestCanTransition(t *testing.T) {
	all := []string{"pending_new", "new", "partially_filled", "filled", "canceled", "rejected", "expired"}
	allowed := map[[2]string]bool{}
	for _, to := range []string{"new", "partially_filled", "filled", "canceled", "rejected", "expired"} {
		allowed[[2]string{"pending_new", to}] = true
	}
	for _, to := range []string{"partially_filled", "filled", "canceled", "expired"} {
		allowed[[2]string{"new", to}] = true
		allowed[[2]string{"partially_filled", to}] = true
	}
	for _, from := range all {
		for _, to := range all {
			if got := CanTransition(from, to); got != allowed[[2]string{from, to}] {
				t.Errorf("CanTransition(%s,%s)=%v", from, to, got)
			}
		}
	}
	if CanTransition("bogus", "new") || CanTransition("new", "bogus") {
		t.Error("unknown status must be forbidden")
	}
}

func TestIsOpenStatus(t *testing.T) {
	for s, want := range map[string]bool{"pending_new": true, "new": true, "partially_filled": true, "filled": false, "canceled": false, "": false} {
		if IsOpenStatus(s) != want {
			t.Errorf("IsOpenStatus(%q) != %v", s, want)
		}
	}
}

func TestShouldApplyOrder(t *testing.T) {
	tests := []struct {
		name           string
		stored, next   string
		storedMs, newM int64
		want           bool
	}{
		{"forward", "new", "filled", 10, 5, true},
		{"regress", "filled", "new", 10, 20, false},
		{"same newer", "new", "new", 10, 11, true},
		{"same equal", "new", "new", 10, 10, true},
		{"same older", "new", "new", 10, 9, false},
		{"terminal same newer", "filled", "filled", 10, 11, true},
		{"reopen rejected", "rejected", "new", 10, 11, true},
		{"reopen expired", "expired", "partially_filled", 10, 11, true},
		{"canceled stays", "canceled", "new", 10, 11, false},
	}
	for _, tt := range tests {
		if got := shouldApplyOrder(tt.stored, tt.storedMs, tt.next, tt.newM); got != tt.want {
			t.Errorf("%s: got %v", tt.name, got)
		}
	}
}

func TestCanReopen(t *testing.T) {
	all := []string{"pending_new", "new", "partially_filled", "filled", "canceled", "rejected", "expired"}
	for _, from := range all {
		for _, to := range all {
			want := (from == "rejected" || from == "expired") && (to == "new" || to == "partially_filled" || to == "filled")
			if got := CanReopen(from, to); got != want {
				t.Errorf("CanReopen(%s,%s)=%v", from, to, got)
			}
		}
	}
}
