package store

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strconv"

	"github.com/google/uuid"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// BacktestRun mirrors the C7 BacktestRun DTO.
type BacktestRun struct {
	ID               uuid.UUID       `json:"id"`
	UserID           uuid.UUID       `json:"-"`
	Kind             string          `json:"kind"`
	Symbol           string          `json:"symbol"`
	Interval         string          `json:"interval"`
	Params           json.RawMessage `json:"params"`
	RiskLimits       json.RawMessage `json:"risk_limits"`
	StartMs          int64           `json:"start_ms"`
	EndMs            int64           `json:"end_ms"`
	InitialQuote     decimal.Decimal `json:"initial_quote"`
	FeeMakerBps      decimal.Decimal `json:"fee_maker_bps"`
	FeeTakerBps      decimal.Decimal `json:"fee_taker_bps"`
	SlippageBps      decimal.Decimal `json:"slippage_bps"`
	Status           string          `json:"status"`
	ProcessedCandles int64           `json:"processed_candles"`
	TotalCandles     int64           `json:"total_candles"`
	Metrics          json.RawMessage `json:"metrics"` // null until done
	Error            *string         `json:"error"`
	CreatedMs        int64           `json:"created_ms"`
	StartedMs        *int64          `json:"started_ms"`
	FinishedMs       *int64          `json:"finished_ms"`
}

// BacktestCreate is a fully resolved new run (fees already defaulted by the caller).
type BacktestCreate struct {
	Kind         string
	Symbol       string
	Interval     string
	Params       json.RawMessage
	RiskLimits   json.RawMessage
	StartMs      int64
	EndMs        int64
	InitialQuote decimal.Decimal
	FeeMakerBps  decimal.Decimal
	FeeTakerBps  decimal.Decimal
	SlippageBps  decimal.Decimal
}

func backtestFromDB(r db.BacktestRun) BacktestRun {
	var metrics json.RawMessage
	if len(r.Metrics) > 0 {
		metrics = json.RawMessage(r.Metrics)
	}
	return BacktestRun{
		ID: r.ID, UserID: r.UserID, Kind: r.Kind, Symbol: r.Symbol, Interval: r.Interval,
		Params: json.RawMessage(r.Params), RiskLimits: json.RawMessage(r.RiskLimits),
		StartMs: tsToMs(r.StartTime), EndMs: tsToMs(r.EndTime), InitialQuote: r.InitialQuote,
		FeeMakerBps: r.FeeMakerBps, FeeTakerBps: r.FeeTakerBps, SlippageBps: r.SlippageBps, Status: r.Status,
		ProcessedCandles: r.ProcessedCandles, TotalCandles: r.TotalCandles, Metrics: metrics, Error: textPtr(r.Error),
		CreatedMs: tsToMs(r.CreatedAt), StartedMs: tsToMsPtr(r.StartedAt), FinishedMs: tsToMsPtr(r.FinishedAt),
	}
}

// CreateBacktest inserts a queued run.
func (s *Store) CreateBacktest(ctx context.Context, userID uuid.UUID, in BacktestCreate) (BacktestRun, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.CreateBacktest(ctx, db.CreateBacktestParams{
		UserID: userID, Kind: in.Kind, Symbol: in.Symbol, Interval: in.Interval,
		Params: jsonOr(in.Params, "{}"), RiskLimits: jsonOr(in.RiskLimits, "null"),
		StartTime: msToTS(in.StartMs), EndTime: msToTS(in.EndMs), InitialQuote: in.InitialQuote,
		FeeMakerBps: in.FeeMakerBps, FeeTakerBps: in.FeeTakerBps, SlippageBps: in.SlippageBps,
	})
	if err != nil {
		return BacktestRun{}, mapErr("create backtest", err)
	}
	return backtestFromDB(r), nil
}

// GetBacktest returns one of the user's runs (ErrNotFound otherwise).
func (s *Store) GetBacktest(ctx context.Context, userID, id uuid.UUID) (BacktestRun, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetBacktest(ctx, db.GetBacktestParams{ID: id, UserID: userID})
	if err != nil {
		return BacktestRun{}, mapErr("get backtest", err)
	}
	return backtestFromDB(r), nil
}

// GetBacktestByID returns a run regardless of owner (runner side).
func (s *Store) GetBacktestByID(ctx context.Context, id uuid.UUID) (BacktestRun, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetBacktestByID(ctx, id)
	if err != nil {
		return BacktestRun{}, mapErr("get backtest", err)
	}
	return backtestFromDB(r), nil
}

// ListBacktests returns the user's runs, newest first (created_ms, id), and the next cursor
// (nil = last page). cursor "" = first page; a malformed cursor → ErrInvalidCursor.
func (s *Store) ListBacktests(ctx context.Context, userID uuid.UUID, limit int, cursor string) ([]BacktestRun, *string, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	lim := clampLimit(limit, 100, 500)
	curTS, curPK, err := uuidCursor(cursor)
	if err != nil {
		return nil, nil, err
	}
	rows, err := s.q.ListBacktests(ctx, db.ListBacktestsParams{UserID: userID, CursorTs: curTS, CursorPk: curPK, Lim: lim})
	if err != nil {
		return nil, nil, mapErr("list backtests", err)
	}
	items := make([]BacktestRun, 0, len(rows))
	for _, r := range rows {
		items = append(items, backtestFromDB(r))
	}
	var next *string
	if len(items) == int(lim) {
		last := items[len(items)-1]
		v := EncodeCursor(last.CreatedMs, last.ID.String())
		next = &v
	}
	return items, next, nil
}

// ClaimQueuedBacktest moves the oldest queued run to running (FOR UPDATE SKIP LOCKED).
// No queued run → ErrNotFound.
func (s *Store) ClaimQueuedBacktest(ctx context.Context) (BacktestRun, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.ClaimQueuedBacktest(ctx)
	if err != nil {
		return BacktestRun{}, mapErr("claim backtest", err)
	}
	return backtestFromDB(r), nil
}

// UpdateBacktestProgress records progress of a running run (ErrNotFound if not running).
func (s *Store) UpdateBacktestProgress(ctx context.Context, id uuid.UUID, processed, total uint64) error {
	p, err := u64ToI64("processed_candles", processed)
	if err != nil {
		return err
	}
	t, err := u64ToI64("total_candles", total)
	if err != nil {
		return err
	}
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.UpdateBacktestProgress(ctx, db.UpdateBacktestProgressParams{ID: id, ProcessedCandles: p, TotalCandles: t})
	if err != nil {
		return mapErr("update backtest progress", err)
	}
	if n == 0 {
		return fmt.Errorf("update backtest progress %s: %w", id, ErrNotFound)
	}
	return nil
}

// InsertEquity bulk-loads equity points via COPY. Returns rows copied.
func (s *Store) InsertEquity(ctx context.Context, runID uuid.UUID, points []*enginepb.EquityPoint) (int64, error) {
	rows := make([]db.InsertEquityParams, 0, len(points))
	for _, p := range points {
		eq, err := parseDec("equity_point.equity", p.GetEquity())
		if err != nil {
			return 0, err
		}
		rows = append(rows, db.InsertEquityParams{RunID: runID, Ts: msToTS(p.GetTsMs()), Equity: eq})
	}
	if len(rows) == 0 {
		return 0, nil
	}
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.InsertEquity(ctx, rows)
	if err != nil {
		return 0, mapErr("insert equity", err)
	}
	return n, nil
}

// InsertBacktestFills stores backtest fills in one tx; duplicate (run, seq) is ignored.
func (s *Store) InsertBacktestFills(ctx context.Context, runID uuid.UUID, fills []*enginepb.BacktestFill) error {
	params := make([]db.InsertBacktestFillParams, 0, len(fills))
	for _, bf := range fills {
		f, err := FillFromProto(bf.GetFill())
		if err != nil {
			return err
		}
		if bf.GetSeq() > math.MaxInt32 {
			return fmt.Errorf("insert backtest fill: seq %d overflows integer", bf.GetSeq())
		}
		params = append(params, db.InsertBacktestFillParams{
			RunID: runID, Seq: int32(bf.GetSeq()), ClientOrderID: f.ClientOrderID, Side: f.Side, Price: f.Price,
			Qty: f.Qty, Fee: f.Fee, FeeAsset: f.FeeAsset, Liquidity: f.Liquidity, Ts: msToTS(f.TsMs),
		})
	}
	if len(params) == 0 {
		return nil
	}
	return s.InTx(ctx, func(q *db.Queries) error {
		for _, p := range params {
			if _, err := q.InsertBacktestFill(ctx, p); err != nil {
				return mapErr("insert backtest fill", err)
			}
		}
		return nil
	})
}

// FinishBacktest ends a running run with status done|failed|canceled, optional metrics and error.
// Missing → ErrNotFound; not running → ErrConflict.
func (s *Store) FinishBacktest(ctx context.Context, id uuid.UUID, status string, metrics *enginepb.BacktestMetrics, errMsg *string) (BacktestRun, error) {
	switch status {
	case "done", "failed", "canceled":
	default:
		return BacktestRun{}, fmt.Errorf("finish backtest: invalid status %q", status)
	}
	var mj []byte
	if metrics != nil {
		m, err := BacktestMetricsFromProto(metrics)
		if err != nil {
			return BacktestRun{}, err
		}
		if mj, err = json.Marshal(m); err != nil {
			return BacktestRun{}, fmt.Errorf("finish backtest: marshal metrics: %w", err)
		}
	}
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.FinishBacktest(ctx, db.FinishBacktestParams{ID: id, Status: status, Metrics: mj, Error: ptrText(errMsg)})
	if err != nil {
		err = mapErr("finish backtest", err)
		if errors.Is(err, ErrNotFound) {
			if _, gerr := s.q.GetBacktestByID(ctx, id); gerr != nil {
				return BacktestRun{}, mapErr("get backtest", gerr)
			}
			return BacktestRun{}, fmt.Errorf("finish backtest %s: not running: %w", id, ErrConflict)
		}
		return BacktestRun{}, err
	}
	return backtestFromDB(r), nil
}

// CancelQueued cancels a queued run of the user. Missing → ErrNotFound; not queued → ErrConflict
// (the current run is returned alongside so a running run can be canceled by the runner).
func (s *Store) CancelQueued(ctx context.Context, userID, id uuid.UUID) (BacktestRun, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.CancelQueuedBacktest(ctx, db.CancelQueuedBacktestParams{ID: id, UserID: userID})
	if err == nil {
		return backtestFromDB(r), nil
	}
	err = mapErr("cancel backtest", err)
	if !errors.Is(err, ErrNotFound) {
		return BacktestRun{}, err
	}
	cur, gerr := s.q.GetBacktest(ctx, db.GetBacktestParams{ID: id, UserID: userID})
	if gerr != nil {
		return BacktestRun{}, mapErr("get backtest", gerr)
	}
	return backtestFromDB(cur), fmt.Errorf("cancel backtest %s: status %s: %w", id, cur.Status, ErrConflict)
}

// FailRunningOnStartup marks every running run failed ("api restarted"). Returns rows changed.
func (s *Store) FailRunningOnStartup(ctx context.Context) (int64, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.FailRunningBacktests(ctx, "api restarted")
	return n, mapErr("fail running backtests", err)
}

// ListEquity returns the run's equity curve, oldest first (empty if not the user's run).
func (s *Store) ListEquity(ctx context.Context, userID, runID uuid.UUID) ([]EquityPoint, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListEquity(ctx, db.ListEquityParams{RunID: runID, UserID: userID})
	if err != nil {
		return nil, mapErr("list equity", err)
	}
	items := make([]EquityPoint, 0, len(rows))
	for _, r := range rows {
		items = append(items, EquityPoint{TsMs: tsToMs(r.Ts), Equity: r.Equity})
	}
	return items, nil
}

// ListBacktestFills returns the run's fills as C2 Fill, oldest first (fill_id = seq, mode backtest,
// strategy_id null).
func (s *Store) ListBacktestFills(ctx context.Context, userID, runID uuid.UUID) ([]Fill, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListBacktestFills(ctx, db.ListBacktestFillsParams{RunID: runID, UserID: userID})
	if err != nil {
		return nil, mapErr("list backtest fills", err)
	}
	items := make([]Fill, 0, len(rows))
	for _, r := range rows {
		items = append(items, Fill{
			FillID: strconv.Itoa(int(r.Seq)), ClientOrderID: r.ClientOrderID, Symbol: r.Symbol, Side: r.Side,
			Price: r.Price, Qty: r.Qty, Fee: r.Fee, FeeAsset: r.FeeAsset, Liquidity: r.Liquidity, Mode: "backtest",
			TsMs: tsToMs(r.Ts),
		})
	}
	return items, nil
}
