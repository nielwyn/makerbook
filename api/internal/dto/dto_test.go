package dto

import "testing"

func TestEngineStatusEqual(t *testing.T) {
	a, b := "r1", "r1"
	c := "r2"
	ms := int64(5)
	tests := []struct {
		name string
		x, y EngineStatus
		want bool
	}{
		{"zero", EngineStatus{}, EngineStatus{}, true},
		{"same ptr values", EngineStatus{EngineRunID: &a, StartedMs: &ms}, EngineStatus{EngineRunID: &b, StartedMs: &ms}, true},
		{"different run", EngineStatus{EngineRunID: &a}, EngineStatus{EngineRunID: &c}, false},
		{"nil vs set", EngineStatus{EngineRunID: &a}, EngineStatus{}, false},
		{"connected", EngineStatus{Connected: true}, EngineStatus{}, false},
	}
	for _, tt := range tests {
		if got := tt.x.Equal(tt.y); got != tt.want {
			t.Errorf("%s: got %v", tt.name, got)
		}
	}
}
