package grpcclient

import (
	"errors"
	"fmt"

	"github.com/google/uuid"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
)

var intervals = map[string]enginepb.Interval{
	"1m": enginepb.Interval_INTERVAL_1M, "5m": enginepb.Interval_INTERVAL_5M, "15m": enginepb.Interval_INTERVAL_15M,
	"1h": enginepb.Interval_INTERVAL_1H, "4h": enginepb.Interval_INTERVAL_4H, "1d": enginepb.Interval_INTERVAL_1D,
}

var kinds = map[string]enginepb.StrategyKind{
	"dca": enginepb.StrategyKind_STRATEGY_KIND_DCA, "ema_cross_rsi": enginepb.StrategyKind_STRATEGY_KIND_EMA_CROSS_RSI,
	"ml": enginepb.StrategyKind_STRATEGY_KIND_ML, "trend_vol": enginepb.StrategyKind_STRATEGY_KIND_TREND_VOL,
}

var modes = map[string]enginepb.Mode{
	"backtest": enginepb.Mode_MODE_BACKTEST, "paper": enginepb.Mode_MODE_PAPER, "live": enginepb.Mode_MODE_LIVE,
}

// IntervalFromString maps a C1 interval string to the proto enum.
func IntervalFromString(s string) (enginepb.Interval, error) {
	if v, ok := intervals[s]; ok {
		return v, nil
	}
	return 0, fmt.Errorf("invalid interval %q", s)
}

// KindFromString maps a C1 strategy_kind string to the proto enum.
func KindFromString(s string) (enginepb.StrategyKind, error) {
	if v, ok := kinds[s]; ok {
		return v, nil
	}
	return 0, fmt.Errorf("invalid strategy kind %q", s)
}

// ModeFromString maps a C1 mode string to the proto enum.
func ModeFromString(s string) (enginepb.Mode, error) {
	if v, ok := modes[s]; ok {
		return v, nil
	}
	return 0, fmt.Errorf("invalid mode %q", s)
}

// RiskLimitsToProto converts C2 RiskLimits to the proto message.
func RiskLimitsToProto(r store.RiskLimits) *enginepb.RiskLimits {
	return &enginepb.RiskLimits{
		MaxOrderQuote: r.MaxOrderQuote.String(), MaxPositionQuote: r.MaxPositionQuote.String(),
		MaxDailyLossQuote: r.MaxDailyLossQuote.String(), MaxDrawdownPct: r.MaxDrawdownPct.String(),
		MaxOpenOrders: r.MaxOpenOrders,
	}
}

// PositionToProto converts a stored position to the proto message (StartStrategy.initial_position).
func PositionToProto(p store.Position) *enginepb.Position {
	return &enginepb.Position{
		StrategyId: p.StrategyID.String(), Symbol: p.Symbol, Qty: p.Qty.String(),
		AvgEntryPrice: p.AvgEntryPrice.String(), RealizedPnl: p.RealizedPnl.String(),
		FeesPaidQuote: p.FeesPaidQuote.String(), UpdatedMs: p.UpdatedMs, OtherFees: otherFeesToProto(p.OtherFees),
	}
}

func otherFeesToProto(m map[string]decimal.Decimal) map[string]string {
	if len(m) == 0 {
		return nil
	}
	out := make(map[string]string, len(m))
	for k, v := range m {
		out[k] = v.String()
	}
	return out
}

// StatusFromProto builds a connected EngineStatus from a GetStatus response.
func StatusFromProto(st *enginepb.GetStatusResponse) dto.EngineStatus {
	out := dto.EngineStatus{Connected: true, Halted: st.GetHalted(), LiveEnabled: st.GetLiveEnabled()}
	if v := st.GetEngineRunId(); v != "" {
		out.EngineRunID = &v
	}
	if v := st.GetVersion(); v != "" {
		out.Version = &v
	}
	if v := st.GetStartedMs(); v != 0 {
		out.StartedMs = &v
	}
	return out
}

// eventKind returns the C1 kind of an event ("" for an empty oneof).
func eventKind(ev *enginepb.EngineEvent) string {
	switch ev.GetEvent().(type) {
	case *enginepb.EngineEvent_OrderUpdate:
		return "order_update"
	case *enginepb.EngineEvent_Fill:
		return "fill"
	case *enginepb.EngineEvent_Position:
		return "position"
	case *enginepb.EngineEvent_StrategyStatus:
		return "strategy_status"
	case *enginepb.EngineEvent_Signal:
		return "signal"
	case *enginepb.EngineEvent_RiskRejected:
		return "risk_rejected"
	case *enginepb.EngineEvent_Halted:
		return "halted"
	case *enginepb.EngineEvent_Resumed:
		return "resumed"
	}
	return ""
}

// validateEvent runs the same conversions Store.ApplyEvent does, without touching the DB, so a
// conversion failure (bad decimal/uuid/unspecified enum) can be told apart from a DB failure.
func validateEvent(ev *enginepb.EngineEvent) error {
	if ev.GetEngineRunId() == "" || ev.GetSeq() == 0 {
		return errors.New("missing engine_run_id or seq")
	}
	var err error
	switch e := ev.GetEvent().(type) {
	case *enginepb.EngineEvent_OrderUpdate:
		_, err = store.OrderFromProto(e.OrderUpdate)
	case *enginepb.EngineEvent_Fill:
		_, err = store.FillFromProto(e.Fill)
	case *enginepb.EngineEvent_Position:
		_, err = store.PositionFromProto(e.Position)
	case *enginepb.EngineEvent_StrategyStatus:
		if _, err = uuid.Parse(e.StrategyStatus.GetStrategyId()); err == nil && store.EnumString(e.StrategyStatus.GetState()) == "" {
			err = errors.New("unspecified strategy state")
		}
	case *enginepb.EngineEvent_Signal:
		_, err = store.SignalFromProto(e.Signal)
	case *enginepb.EngineEvent_RiskRejected:
		if _, err = uuid.Parse(e.RiskRejected.GetStrategyId()); err == nil {
			_, err = store.SignalFromProto(e.RiskRejected.GetSignal())
		}
	case *enginepb.EngineEvent_Halted, *enginepb.EngineEvent_Resumed:
	default:
		err = errors.New("empty event")
	}
	return err
}
