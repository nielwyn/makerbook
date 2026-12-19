// Package grpcclient talks to the engine over gRPC: the Engine client, the event consumer, the
// status poller and the market-stream manager.
package grpcclient

import (
	"context"
	"fmt"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/credentials/insecure"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

// unaryTimeout bounds a unary call whose context carries no deadline.
const unaryTimeout = 5 * time.Second

// Engine is the engine API used by the rest of the API process.
type Engine interface {
	StartStrategy(ctx context.Context, r *enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error)
	StopStrategy(ctx context.Context, r *enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error)
	Halt(ctx context.Context, reason string) (*enginepb.HaltResponse, error)
	Resume(ctx context.Context, reason string) error
	GetStatus(ctx context.Context) (*enginepb.GetStatusResponse, error)
	RunBacktest(ctx context.Context, r *enginepb.RunBacktestRequest) (enginepb.EngineService_RunBacktestClient, error)
	StreamMarket(ctx context.Context, symbol string, interval enginepb.Interval) (enginepb.EngineService_StreamMarketClient, error)
	StreamEvents(ctx context.Context, runID string, afterSeq uint64) (enginepb.EngineService_StreamEventsClient, error)
	SetExchangeCredentials(ctx context.Context, r *enginepb.SetExchangeCredentialsRequest) error
}

// Client is the grpc-go implementation of Engine.
type Client struct {
	conn *grpc.ClientConn
	c    enginepb.EngineServiceClient
}

var _ Engine = (*Client)(nil)

// Dial creates a lazily-connecting, insecure (plaintext, local) client for addr.
func Dial(addr string) (*Client, error) {
	conn, err := grpc.NewClient(addr, grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		return nil, fmt.Errorf("dial engine %s: %w", addr, err)
	}
	return &Client{conn: conn, c: enginepb.NewEngineServiceClient(conn)}, nil
}

// Close closes the connection.
func (c *Client) Close() error { return c.conn.Close() }

func withDeadline(ctx context.Context) (context.Context, context.CancelFunc) {
	if _, ok := ctx.Deadline(); ok {
		return ctx, func() {}
	}
	return context.WithTimeout(ctx, unaryTimeout)
}

// StartStrategy starts a strategy on the engine.
func (c *Client) StartStrategy(ctx context.Context, r *enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	return c.c.StartStrategy(ctx, r)
}

// StopStrategy stops a strategy on the engine.
func (c *Client) StopStrategy(ctx context.Context, r *enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	return c.c.StopStrategy(ctx, r)
}

// Halt engages the kill switch.
func (c *Client) Halt(ctx context.Context, reason string) (*enginepb.HaltResponse, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	return c.c.Halt(ctx, &enginepb.HaltRequest{Reason: reason})
}

// Resume clears the kill switch.
func (c *Client) Resume(ctx context.Context, reason string) error {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	_, err := c.c.Resume(ctx, &enginepb.ResumeRequest{Reason: reason})
	return err
}

// GetStatus returns the engine status snapshot.
func (c *Client) GetStatus(ctx context.Context) (*enginepb.GetStatusResponse, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	return c.c.GetStatus(ctx, &enginepb.GetStatusRequest{})
}

// RunBacktest starts a backtest stream; cancel ctx to cancel the run.
func (c *Client) RunBacktest(ctx context.Context, r *enginepb.RunBacktestRequest) (enginepb.EngineService_RunBacktestClient, error) {
	return c.c.RunBacktest(ctx, r)
}

// StreamMarket streams market updates for (symbol, interval) until ctx is canceled.
func (c *Client) StreamMarket(ctx context.Context, symbol string, interval enginepb.Interval) (enginepb.EngineService_StreamMarketClient, error) {
	return c.c.StreamMarket(ctx, &enginepb.StreamMarketRequest{Symbol: symbol, Interval: interval})
}

// StreamEvents streams engine events with seq > afterSeq of runID until ctx is canceled.
func (c *Client) StreamEvents(ctx context.Context, runID string, afterSeq uint64) (enginepb.EngineService_StreamEventsClient, error) {
	return c.c.StreamEvents(ctx, &enginepb.StreamEventsRequest{EngineRunId: runID, AfterSeq: afterSeq})
}

// SetExchangeCredentials forwards testnet credentials. The request is never logged.
func (c *Client) SetExchangeCredentials(ctx context.Context, r *enginepb.SetExchangeCredentialsRequest) error {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	_, err := c.c.SetExchangeCredentials(ctx, r)
	return err
}
