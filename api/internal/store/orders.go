package store

import (
	"context"
	"errors"
	"fmt"
	"strconv"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// Order mirrors C2 Order (C7 DTO).
type Order struct {
	ClientOrderID   string           `json:"client_order_id"`
	ExchangeOrderID *string          `json:"exchange_order_id"`
	StrategyID      *uuid.UUID       `json:"strategy_id"`
	Symbol          string           `json:"symbol"`
	Side            string           `json:"side"`
	OrderType       string           `json:"order_type"`
	TimeInForce     string           `json:"time_in_force"`
	Price           *decimal.Decimal `json:"price"`
	Qty             decimal.Decimal  `json:"qty"`
	FilledQty       decimal.Decimal  `json:"filled_qty"`
	AvgFillPrice    *decimal.Decimal `json:"avg_fill_price"`
	Status          string           `json:"status"`
	Mode            string           `json:"mode"`
	RejectReason    *string          `json:"reject_reason"`
	CreatedMs       int64            `json:"created_ms"`
	UpdatedMs       int64            `json:"updated_ms"`
}

// Fill mirrors C2 Fill (C7 DTO).
type Fill struct {
	FillID        string          `json:"fill_id"`
	ClientOrderID string          `json:"client_order_id"`
	StrategyID    *uuid.UUID      `json:"strategy_id"`
	Symbol        string          `json:"symbol"`
	Side          string          `json:"side"`
	Price         decimal.Decimal `json:"price"`
	Qty           decimal.Decimal `json:"qty"`
	Fee           decimal.Decimal `json:"fee"`
	FeeAsset      string          `json:"fee_asset"`
	Liquidity     string          `json:"liquidity"`
	Mode          string          `json:"mode"`
	TsMs          int64           `json:"ts_ms"`
}

// Position mirrors C2 Position (C7 DTO).
type Position struct {
	StrategyID    uuid.UUID       `json:"strategy_id"`
	Symbol        string          `json:"symbol"`
	Qty           decimal.Decimal `json:"qty"`
	AvgEntryPrice decimal.Decimal `json:"avg_entry_price"`
	RealizedPnl   decimal.Decimal `json:"realized_pnl"`
	FeesPaidQuote decimal.Decimal `json:"fees_paid_quote"`
	UpdatedMs     int64           `json:"updated_ms"`
}

// OrderFilter selects a page of orders. Limit ≤ 0 → 100, > 500 → 500.
type OrderFilter struct {
	StrategyID *uuid.UUID
	Status     string // "" = any
	Limit      int
	Cursor     string // "" = first page; else next_cursor of the previous page
}

// FillFilter selects a page of fills. Limit ≤ 0 → 100, > 500 → 500.
type FillFilter struct {
	StrategyID *uuid.UUID
	Limit      int
	Cursor     string // "" = first page; else next_cursor of the previous page
}

// clampLimit applies the C7 pagination bounds.
func clampLimit(n, def, max int) int32 {
	if n <= 0 {
		return int32(def)
	}
	if n > max {
		return int32(max)
	}
	return int32(n)
}

func orderFromDB(r db.Order) Order {
	return Order{
		ClientOrderID: r.ClientOrderID, ExchangeOrderID: textPtr(r.ExchangeOrderID), StrategyID: nullUUIDPtr(r.StrategyID),
		Symbol: r.Symbol, Side: r.Side, OrderType: r.OrderType, TimeInForce: r.TimeInForce,
		Price: nullDecPtr(r.Price), Qty: r.Qty, FilledQty: r.FilledQty, AvgFillPrice: nullDecPtr(r.AvgFillPrice),
		Status: r.Status, Mode: r.Mode, RejectReason: textPtr(r.RejectReason),
		CreatedMs: tsToMs(r.CreatedAt), UpdatedMs: tsToMs(r.UpdatedAt),
	}
}

func fillFromDB(r db.Fill) Fill {
	return Fill{
		FillID: r.FillID, ClientOrderID: r.ClientOrderID, StrategyID: nullUUIDPtr(r.StrategyID), Symbol: r.Symbol,
		Side: r.Side, Price: r.Price, Qty: r.Qty, Fee: r.Fee, FeeAsset: r.FeeAsset, Liquidity: r.Liquidity,
		Mode: r.Mode, TsMs: tsToMs(r.Ts),
	}
}

func positionFromDB(r db.Position) Position {
	return Position{
		StrategyID: r.StrategyID, Symbol: r.Symbol, Qty: r.Qty, AvgEntryPrice: r.AvgEntryPrice,
		RealizedPnl: r.RealizedPnl, FeesPaidQuote: r.FeesPaidQuote, UpdatedMs: tsToMs(r.UpdatedAt),
	}
}

// applyOrder upserts an order per C4 rule 5. Returns whether the row changed.
func applyOrder(ctx context.Context, q *db.Queries, o Order) (bool, error) {
	stored, err := q.GetOrderForUpdate(ctx, o.ClientOrderID)
	if errors.Is(err, pgx.ErrNoRows) {
		n, err := q.InsertOrder(ctx, db.InsertOrderParams{
			ClientOrderID: o.ClientOrderID, ExchangeOrderID: ptrText(o.ExchangeOrderID), StrategyID: ptrNullUUID(o.StrategyID),
			Symbol: o.Symbol, Side: o.Side, OrderType: o.OrderType, TimeInForce: o.TimeInForce,
			Price: ptrNullDec(o.Price), Qty: o.Qty, FilledQty: o.FilledQty, AvgFillPrice: ptrNullDec(o.AvgFillPrice),
			Status: o.Status, Mode: o.Mode, RejectReason: ptrText(o.RejectReason),
			CreatedAt: msToTS(o.CreatedMs), UpdatedAt: msToTS(o.UpdatedMs),
		})
		if err != nil {
			return false, fmt.Errorf("insert order %s: %w", o.ClientOrderID, err)
		}
		if n == 1 {
			return true, nil
		}
		stored, err = q.GetOrderForUpdate(ctx, o.ClientOrderID)
	}
	if err != nil {
		return false, fmt.Errorf("get order %s: %w", o.ClientOrderID, err)
	}
	if !shouldApplyOrder(stored.Status, tsToMs(stored.UpdatedAt), o.Status, o.UpdatedMs) {
		return false, nil
	}
	err = q.UpdateOrder(ctx, db.UpdateOrderParams{
		ExchangeOrderID: ptrText(o.ExchangeOrderID), StrategyID: ptrNullUUID(o.StrategyID), Price: ptrNullDec(o.Price),
		Qty: o.Qty, FilledQty: o.FilledQty, AvgFillPrice: ptrNullDec(o.AvgFillPrice), Status: o.Status,
		RejectReason: ptrText(o.RejectReason), UpdatedAt: msToTS(o.UpdatedMs), ClientOrderID: o.ClientOrderID,
	})
	if err != nil {
		return false, fmt.Errorf("update order %s: %w", o.ClientOrderID, err)
	}
	return true, nil
}

// applyPosition upserts a position only if it is not older than the stored one.
func applyPosition(ctx context.Context, q *db.Queries, p Position) (bool, error) {
	n, err := q.UpsertPosition(ctx, db.UpsertPositionParams{
		StrategyID: p.StrategyID, Symbol: p.Symbol, Qty: p.Qty, AvgEntryPrice: p.AvgEntryPrice,
		RealizedPnl: p.RealizedPnl, FeesPaidQuote: p.FeesPaidQuote, UpdatedAt: msToTS(p.UpdatedMs),
	})
	if err != nil {
		return false, fmt.Errorf("upsert position %s/%s: %w", p.StrategyID, p.Symbol, err)
	}
	return n == 1, nil
}

// OpenClientOrderIDs returns the client_order_ids of the strategy's orders with an open
// status (IsOpenStatus), sorted. Sent as StartStrategy owned_client_order_ids for live starts.
func (s *Store) OpenClientOrderIDs(ctx context.Context, strategyID uuid.UUID) ([]string, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListOpenClientOrderIDs(ctx, uuid.NullUUID{UUID: strategyID, Valid: true})
	if err != nil {
		return nil, mapErr("list open client order ids", err)
	}
	ids := make([]string, 0, len(rows))
	for _, r := range rows {
		if IsOpenStatus(r.Status) {
			ids = append(ids, r.ClientOrderID)
		}
	}
	return ids, nil
}

// ListOrders returns the user's orders, newest created first (created_ms, client_order_id),
// and the next cursor (nil = last page). A malformed cursor → ErrInvalidCursor.
func (s *Store) ListOrders(ctx context.Context, userID uuid.UUID, f OrderFilter) ([]Order, *string, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	lim := clampLimit(f.Limit, 100, 500)
	curTS, curPK, err := textCursor(f.Cursor)
	if err != nil {
		return nil, nil, err
	}
	status := ptrText(nil)
	if f.Status != "" {
		status = ptrText(&f.Status)
	}
	rows, err := s.q.ListOrders(ctx, db.ListOrdersParams{
		UserID: userID, StrategyID: ptrNullUUID(f.StrategyID), Status: status, CursorTs: curTS, CursorPk: curPK, Lim: lim,
	})
	if err != nil {
		return nil, nil, mapErr("list orders", err)
	}
	items := make([]Order, 0, len(rows))
	for _, r := range rows {
		items = append(items, orderFromDB(r))
	}
	var next *string
	if len(items) == int(lim) {
		last := items[len(items)-1]
		v := EncodeCursor(last.CreatedMs, last.ClientOrderID)
		next = &v
	}
	return items, next, nil
}

// ListFills returns the user's fills, newest first (ts_ms, fills.id row id), and the next
// cursor (nil = last page). A malformed cursor → ErrInvalidCursor.
func (s *Store) ListFills(ctx context.Context, userID uuid.UUID, f FillFilter) ([]Fill, *string, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	lim := clampLimit(f.Limit, 100, 500)
	curTS, curPK, err := int8Cursor(f.Cursor)
	if err != nil {
		return nil, nil, err
	}
	rows, err := s.q.ListFills(ctx, db.ListFillsParams{
		UserID: userID, StrategyID: ptrNullUUID(f.StrategyID), CursorTs: curTS, CursorPk: curPK, Lim: lim,
	})
	if err != nil {
		return nil, nil, mapErr("list fills", err)
	}
	items := make([]Fill, 0, len(rows))
	for _, r := range rows {
		items = append(items, fillFromDB(r))
	}
	var next *string
	if len(items) == int(lim) {
		last := rows[len(rows)-1]
		v := EncodeCursor(tsToMs(last.Ts), strconv.FormatInt(last.ID, 10))
		next = &v
	}
	return items, next, nil
}

// ListPositions returns every position of the user's strategies.
func (s *Store) ListPositions(ctx context.Context, userID uuid.UUID) ([]Position, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListPositions(ctx, userID)
	if err != nil {
		return nil, mapErr("list positions", err)
	}
	items := make([]Position, 0, len(rows))
	for _, r := range rows {
		items = append(items, positionFromDB(r))
	}
	return items, nil
}

// GetPosition returns one strategy position (ErrNotFound if flat/never traded).
func (s *Store) GetPosition(ctx context.Context, strategyID uuid.UUID, symbol string) (Position, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetPosition(ctx, db.GetPositionParams{StrategyID: strategyID, Symbol: symbol})
	if err != nil {
		return Position{}, mapErr("get position", err)
	}
	return positionFromDB(r), nil
}

// QuoteBalance = initial_quote_balance + Σ sell notional − Σ buy notional − Σ quote-asset fees.
func (s *Store) QuoteBalance(ctx context.Context, strategyID uuid.UUID) (decimal.Decimal, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	st, err := s.q.GetStrategyByID(ctx, strategyID)
	if err != nil {
		return decimal.Decimal{}, mapErr("quote balance", err)
	}
	quote, err := QuoteAsset(st.Symbol)
	if err != nil {
		return decimal.Decimal{}, err
	}
	flows, err := s.q.FillQuoteFlows(ctx, db.FillQuoteFlowsParams{QuoteAsset: quote, StrategyID: uuid.NullUUID{UUID: strategyID, Valid: true}})
	if err != nil {
		return decimal.Decimal{}, mapErr("quote balance flows", err)
	}
	return st.InitialQuoteBalance.Add(flows.TradeFlow).Sub(flows.QuoteFees), nil
}
