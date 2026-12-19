// Package dto holds C7 DTOs shared by grpcclient, ws, jobs and httpapi (kept here to avoid import
// cycles).
package dto

// EngineStatus is the C7 EngineStatus DTO.
type EngineStatus struct {
	Connected   bool    `json:"connected"`
	EngineRunID *string `json:"engine_run_id"`
	Halted      bool    `json:"halted"`
	LiveEnabled bool    `json:"live_enabled"`
	Version     *string `json:"version"`
	StartedMs   *int64  `json:"started_ms"`
}

// Equal reports whether two statuses carry the same values.
func (s EngineStatus) Equal(o EngineStatus) bool {
	return s.Connected == o.Connected && s.Halted == o.Halted && s.LiveEnabled == o.LiveEnabled &&
		eqPtr(s.EngineRunID, o.EngineRunID) && eqPtr(s.Version, o.Version) && eqPtr(s.StartedMs, o.StartedMs)
}

func eqPtr[T comparable](a, b *T) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
}

// BacktestProgress is the backtest_progress WS frame data.
type BacktestProgress struct {
	RunID            string `json:"run_id"`
	ProcessedCandles uint64 `json:"processed_candles"`
	TotalCandles     uint64 `json:"total_candles"`
}

// BacktestFinished is the backtest_finished WS frame data.
type BacktestFinished struct {
	RunID  string `json:"run_id"`
	Status string `json:"status"`
}
