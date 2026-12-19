# syntax=docker/dockerfile:1
# makerbook engine image (step 12). Build context: engine/. The proto lives outside it and is
# passed as the named build context "proto":
#   docker build --build-context proto=../proto -t makerbook-engine engine
# Default build has no `ml` feature (that would download ONNX Runtime at build time).

FROM rust:1-bookworm AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*
# Use the image's toolchain instead of letting rust-toolchain.toml download "stable" again.
ENV RUSTUP_TOOLCHAIN=${RUST_VERSION}
WORKDIR /src/engine
COPY . .
# build.rs reads ../../../proto relative to bin/engine, i.e. /src/proto.
COPY --from=proto engine.proto /src/proto/engine.proto
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/engine/target \
    cargo build --release --locked -p makerbook-engine -p makerbook-backtest --bins \
    && mkdir -p /out \
    && cp target/release/makerbook-engine target/release/makerbook-import /out/

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates netcat-openbsd \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /home/makerbook makerbook \
    && mkdir -p /data && chown makerbook:makerbook /data
COPY --from=builder /out/makerbook-engine /out/makerbook-import /usr/local/bin/
USER makerbook
ENV MAKERBOOK_ENGINE_LISTEN=0.0.0.0:50051 \
    MAKERBOOK_LIVE_ENABLED=false \
    MAKERBOOK_DATA_DIR=/data
EXPOSE 50051
# Paper mode: no --live flag here, ever. See deploy/docker-compose.yml for the manual opt-in.
CMD ["makerbook-engine"]
