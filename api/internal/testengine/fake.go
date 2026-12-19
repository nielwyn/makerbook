// Package testengine is an in-process fake EngineService for tests: it listens on 127.0.0.1:0 and
// is fully scriptable (events, status, StartStrategy results, backtest and market streams) and
// records SetExchangeCredentials calls.
// It also offers a fresh-schema test Store helper. Never used by production code.
package testengine

import (
	"context"
	"fmt"
	"net"
	"net/url"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
)

// EventsCall records one StreamEvents request.
type EventsCall struct {
	RunID    string
	AfterSeq uint64
}

// CredentialsCall records one SetExchangeCredentials request. The key material is kept only so
// tests can compare it; String (used by %v and %+v) redacts it, so it never reaches a log.
type CredentialsCall struct {
	Exchange  string
	Testnet   bool
	APIKey    string
	APISecret string
	// Deadline is the time left on the call's deadline when it arrived (0 = none).
	Deadline time.Duration
}

// String prints the call with the key material redacted.
func (c CredentialsCall) String() string {
	return fmt.Sprintf("CredentialsCall{Exchange:%s Testnet:%t APIKey:*** APISecret:*** Deadline:%v}", c.Exchange, c.Testnet, c.Deadline)
}

// GoString redacts like String (for %#v).
func (c CredentialsCall) GoString() string { return c.String() }

// MarketKey identifies a market stream.
type MarketKey struct {
	Symbol   string
	Interval enginepb.Interval
}

// Fake is a scriptable EngineService. Exported hook fields may be set before use; use the
// methods for everything that changes while streams are running.
type Fake struct {
	enginepb.UnimplementedEngineServiceServer

	// Addr is the listen address (127.0.0.1:port).
	Addr string

	// StartFunc overrides StartStrategy (default: RUNNING, or FAILED_PRECONDITION when halted).
	StartFunc func(*enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error)
	// StopFunc overrides StopStrategy (default: STOPPED).
	StopFunc func(*enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error)
	// BacktestFunc overrides RunBacktest (default: one progress, one equity chunk, one fill, result).
	BacktestFunc func(*enginepb.RunBacktestRequest, enginepb.EngineService_RunBacktestServer) error

	srv *grpc.Server

	mu          sync.Mutex
	runID       string
	events      []*enginepb.EngineEvent
	changed     chan struct{} // closed + replaced when events change
	kill        chan struct{} // closed + replaced to drop every event stream
	nextFail    []codes.Code  // StreamEvents fails with these codes first, in order
	eventsCalls []EventsCall
	status      *enginepb.GetStatusResponse
	statusErr   error
	halted      bool
	starts      []*enginepb.StartStrategyRequest
	stops       []*enginepb.StopStrategyRequest
	halts       []string
	resumes     []string
	markets     map[MarketKey]int
	marketFeed  map[MarketKey]chan *enginepb.MarketUpdate
	backtests   []*enginepb.RunBacktestRequest
	creds       []CredentialsCall
	credsErr    error
}

// Start launches a fake on 127.0.0.1:0, stopped on test cleanup.
func Start(t testing.TB) *Fake {
	t.Helper()
	lis, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	f := &Fake{
		Addr:       lis.Addr().String(),
		runID:      uuid.NewString(),
		changed:    make(chan struct{}),
		kill:       make(chan struct{}),
		markets:    map[MarketKey]int{},
		marketFeed: map[MarketKey]chan *enginepb.MarketUpdate{},
		srv:        grpc.NewServer(),
	}
	enginepb.RegisterEngineServiceServer(f.srv, f)
	go func() { _ = f.srv.Serve(lis) }()
	t.Cleanup(f.srv.Stop)
	return f
}

// RunID returns the current engine run id.
func (f *Fake) RunID() string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.runID
}

// Emit appends an event (seq and run id are assigned) and returns it.
func (f *Fake) Emit(ev *enginepb.EngineEvent) *enginepb.EngineEvent {
	f.mu.Lock()
	defer f.mu.Unlock()
	ev.EngineRunId = f.runID
	ev.Seq = uint64(len(f.events)) + 1
	f.events = append(f.events, ev)
	close(f.changed)
	f.changed = make(chan struct{})
	return ev
}

// Restart simulates an engine restart: new run id, empty buffer, open streams dropped.
func (f *Fake) Restart() string {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.runID = uuid.NewString()
	f.events = nil
	f.halted = false
	close(f.kill)
	f.kill = make(chan struct{})
	return f.runID
}

// DropStreams ends every open StreamEvents call with UNAVAILABLE.
func (f *Fake) DropStreams() {
	f.mu.Lock()
	defer f.mu.Unlock()
	close(f.kill)
	f.kill = make(chan struct{})
}

// FailNextStreams makes the next StreamEvents calls fail with the given codes, in order.
func (f *Fake) FailNextStreams(c ...codes.Code) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.nextFail = append(f.nextFail, c...)
}

// EventsCalls returns every StreamEvents request so far.
func (f *Fake) EventsCalls() []EventsCall {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]EventsCall(nil), f.eventsCalls...)
}

// SetStatus scripts GetStatus. A nil status returns a default built from the fake's state.
func (f *Fake) SetStatus(st *enginepb.GetStatusResponse, err error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.status, f.statusErr = st, err
}

// SetHalted sets the halted flag.
func (f *Fake) SetHalted(h bool) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.halted = h
}

// Starts returns every StartStrategy request.
func (f *Fake) Starts() []*enginepb.StartStrategyRequest {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]*enginepb.StartStrategyRequest(nil), f.starts...)
}

// Stops returns every StopStrategy request.
func (f *Fake) Stops() []*enginepb.StopStrategyRequest {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]*enginepb.StopStrategyRequest(nil), f.stops...)
}

// Halts returns the reasons of every Halt call.
func (f *Fake) Halts() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.halts...)
}

// Resumes returns the reasons of every Resume call.
func (f *Fake) Resumes() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]string(nil), f.resumes...)
}

// Backtests returns every RunBacktest request.
func (f *Fake) Backtests() []*enginepb.RunBacktestRequest {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]*enginepb.RunBacktestRequest(nil), f.backtests...)
}

// CredentialsCalls returns every SetExchangeCredentials request (key material included, for
// comparison only; never log it).
func (f *Fake) CredentialsCalls() []CredentialsCall {
	f.mu.Lock()
	defer f.mu.Unlock()
	return append([]CredentialsCall(nil), f.creds...)
}

// SetCredentialsError makes SetExchangeCredentials fail with err (nil = succeed). Calls are
// recorded either way.
func (f *Fake) SetCredentialsError(err error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.credsErr = err
}

// MarketStreams returns the number of open StreamMarket calls for (symbol, interval).
func (f *Fake) MarketStreams(symbol string, iv enginepb.Interval) int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.markets[MarketKey{symbol, iv}]
}

// MarketFeed returns the channel whose updates are sent to every StreamMarket call for the key.
func (f *Fake) MarketFeed(symbol string, iv enginepb.Interval) chan<- *enginepb.MarketUpdate {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.feedLocked(MarketKey{symbol, iv})
}

func (f *Fake) feedLocked(k MarketKey) chan *enginepb.MarketUpdate {
	c, ok := f.marketFeed[k]
	if !ok {
		c = make(chan *enginepb.MarketUpdate, 64)
		f.marketFeed[k] = c
	}
	return c
}

// ---------------------------------------------------------------- EngineServiceServer

// StreamEvents replays buffered events with seq > after_seq, then streams live ones.
func (f *Fake) StreamEvents(req *enginepb.StreamEventsRequest, stream enginepb.EngineService_StreamEventsServer) error {
	f.mu.Lock()
	f.eventsCalls = append(f.eventsCalls, EventsCall{req.GetEngineRunId(), req.GetAfterSeq()})
	if len(f.nextFail) > 0 {
		c := f.nextFail[0]
		f.nextFail = f.nextFail[1:]
		f.mu.Unlock()
		return status.Error(c, "scripted failure")
	}
	if req.GetEngineRunId() != "" && req.GetEngineRunId() != f.runID {
		f.mu.Unlock()
		return status.Error(codes.FailedPrecondition, "unknown engine run")
	}
	if req.GetAfterSeq() > uint64(len(f.events)) {
		f.mu.Unlock()
		return status.Error(codes.FailedPrecondition, "after_seq ahead of engine")
	}
	kill := f.kill
	f.mu.Unlock()
	next := req.GetAfterSeq() // index of the next event to send
	for {
		f.mu.Lock()
		pending := append([]*enginepb.EngineEvent(nil), f.events[min(int(next), len(f.events)):]...)
		changed := f.changed
		f.mu.Unlock()
		for _, ev := range pending {
			if err := stream.Send(ev); err != nil {
				return err
			}
			next++
		}
		if len(pending) > 0 {
			continue
		}
		select {
		case <-stream.Context().Done():
			return stream.Context().Err()
		case <-kill:
			return status.Error(codes.Unavailable, "stream dropped")
		case <-changed:
		}
	}
}

// GetStatus returns the scripted status or one built from the fake's state.
func (f *Fake) GetStatus(context.Context, *enginepb.GetStatusRequest) (*enginepb.GetStatusResponse, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.statusErr != nil {
		return nil, f.statusErr
	}
	if f.status != nil {
		return f.status, nil
	}
	return &enginepb.GetStatusResponse{
		EngineRunId: f.runID, LastSeq: uint64(len(f.events)), Halted: f.halted,
		Version: "fake", StartedMs: 1_700_000_000_000,
	}, nil
}

// StartStrategy records the request and answers via StartFunc or the default.
func (f *Fake) StartStrategy(_ context.Context, r *enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
	f.mu.Lock()
	f.starts = append(f.starts, r)
	halted, fn := f.halted, f.StartFunc
	f.mu.Unlock()
	if fn != nil {
		return fn(r)
	}
	if halted {
		return nil, status.Error(codes.FailedPrecondition, "engine halted")
	}
	return &enginepb.StartStrategyResponse{State: enginepb.StrategyState_STRATEGY_STATE_RUNNING}, nil
}

// StopStrategy records the request and answers via StopFunc or STOPPED.
func (f *Fake) StopStrategy(_ context.Context, r *enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error) {
	f.mu.Lock()
	f.stops = append(f.stops, r)
	fn := f.StopFunc
	f.mu.Unlock()
	if fn != nil {
		return fn(r)
	}
	return &enginepb.StopStrategyResponse{State: enginepb.StrategyState_STRATEGY_STATE_STOPPED}, nil
}

// Halt sets the halted flag.
func (f *Fake) Halt(_ context.Context, r *enginepb.HaltRequest) (*enginepb.HaltResponse, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.halts = append(f.halts, r.GetReason())
	f.halted = true
	return &enginepb.HaltResponse{CanceledOrders: 2, StoppedStrategies: 1}, nil
}

// Resume clears the halted flag.
func (f *Fake) Resume(_ context.Context, r *enginepb.ResumeRequest) (*enginepb.ResumeResponse, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.resumes = append(f.resumes, r.GetReason())
	f.halted = false
	return &enginepb.ResumeResponse{}, nil
}

// SetExchangeCredentials records the request and answers with SetCredentialsError's error.
func (f *Fake) SetExchangeCredentials(ctx context.Context, r *enginepb.SetExchangeCredentialsRequest) (*enginepb.SetExchangeCredentialsResponse, error) {
	var d time.Duration
	if dl, ok := ctx.Deadline(); ok {
		d = time.Until(dl)
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	f.creds = append(f.creds, CredentialsCall{
		Exchange: r.GetExchange(), Testnet: r.GetTestnet(), APIKey: r.GetApiKey(), APISecret: r.GetApiSecret(), Deadline: d,
	})
	if f.credsErr != nil {
		return nil, f.credsErr
	}
	return &enginepb.SetExchangeCredentialsResponse{}, nil
}

// RunBacktest answers via BacktestFunc or a short default run.
func (f *Fake) RunBacktest(r *enginepb.RunBacktestRequest, stream enginepb.EngineService_RunBacktestServer) error {
	f.mu.Lock()
	f.backtests = append(f.backtests, r)
	fn := f.BacktestFunc
	f.mu.Unlock()
	if fn != nil {
		return fn(r, stream)
	}
	for _, u := range DefaultBacktest(r) {
		if err := stream.Send(u); err != nil {
			return err
		}
	}
	return nil
}

// DefaultBacktest is the default backtest stream: progress, equity, one fill, result.
func DefaultBacktest(r *enginepb.RunBacktestRequest) []*enginepb.BacktestUpdate {
	return []*enginepb.BacktestUpdate{
		{Update: &enginepb.BacktestUpdate_Progress{Progress: &enginepb.BacktestProgress{ProcessedCandles: 2, TotalCandles: 2}}},
		{Update: &enginepb.BacktestUpdate_Equity{Equity: &enginepb.EquityChunk{Points: []*enginepb.EquityPoint{
			{TsMs: r.GetStartMs(), Equity: "1000"}, {TsMs: r.GetStartMs() + 60_000, Equity: "1001.5"},
		}}}},
		{Update: &enginepb.BacktestUpdate_Fill{Fill: &enginepb.BacktestFill{Seq: 1, Fill: &enginepb.Fill{
			FillId: "1", ClientOrderId: "bt-0000000000000000-0000000000000001", Symbol: r.GetSymbol(),
			Side: enginepb.Side_SIDE_BUY, Price: "50000", Qty: "0.001", Fee: "0.05", FeeAsset: "USDT",
			Liquidity: enginepb.Liquidity_LIQUIDITY_MAKER, Mode: enginepb.Mode_MODE_BACKTEST, TsMs: r.GetStartMs(),
		}}}},
		{Update: &enginepb.BacktestUpdate_Result{Result: &enginepb.BacktestMetrics{
			InitialEquity: "1000", FinalEquity: "1001.5", TotalReturnPct: "0.15", BuyHoldReturnPct: "0.2",
			MaxDrawdownPct: "0", SharpeRatio: "1.2", NumTrades: 1, WinRatePct: "100", FeesPaid: "0.05", ExposurePct: "50",
		}}},
	}
}

// StreamMarket counts the open stream and forwards the key's MarketFeed until canceled.
func (f *Fake) StreamMarket(r *enginepb.StreamMarketRequest, stream enginepb.EngineService_StreamMarketServer) error {
	k := MarketKey{r.GetSymbol(), r.GetInterval()}
	f.mu.Lock()
	f.markets[k]++
	feed := f.feedLocked(k)
	f.mu.Unlock()
	defer func() {
		f.mu.Lock()
		f.markets[k]--
		f.mu.Unlock()
	}()
	for {
		select {
		case <-stream.Context().Done():
			return stream.Context().Err()
		case u := <-feed:
			if err := stream.Send(u); err != nil {
				return err
			}
		}
	}
}

// ---------------------------------------------------------------- test DB

// NewStore returns a Store on a fresh, migrated schema of MAKERBOOK_TEST_DATABASE_URL (skips the test
// when unset); the schema is dropped on cleanup.
func NewStore(t testing.TB) *store.Store {
	t.Helper()
	raw := os.Getenv("MAKERBOOK_TEST_DATABASE_URL")
	if raw == "" {
		t.Skip("MAKERBOOK_TEST_DATABASE_URL unset")
	}
	ctx := context.Background()
	admin, err := store.NewPool(ctx, raw)
	if err != nil {
		t.Fatal(err)
	}
	schema := "t_" + strings.ReplaceAll(uuid.NewString(), "-", "")
	if _, err := admin.Exec(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	q := u.Query()
	q.Set("search_path", schema)
	u.RawQuery = q.Encode()
	pool, err := store.NewPool(ctx, u.String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		pool.Close()
		_, _ = admin.Exec(context.Background(), "DROP SCHEMA "+schema+" CASCADE")
		admin.Close()
	})
	if err := store.Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	return store.New(pool)
}

// SeedUser creates a user with the given email/password and returns its id.
func SeedUser(t testing.TB, s *store.Store, email, password string) uuid.UUID {
	t.Helper()
	ctx := context.Background()
	if err := s.EnsureBootstrapUser(ctx, email, password); err != nil {
		t.Fatal(err)
	}
	u, err := s.UserByEmail(ctx, email)
	if err != nil {
		t.Fatal(err)
	}
	return u.ID
}
