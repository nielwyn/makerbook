# syntax=docker/dockerfile:1
# makerbook API image (step 12). Build context: api/.
FROM golang:1-bookworm AS builder
WORKDIR /src
COPY go.mod go.sum ./
RUN --mount=type=cache,target=/go/pkg/mod go mod download
COPY . .
RUN --mount=type=cache,target=/go/pkg/mod \
    --mount=type=cache,target=/root/.cache/go-build \
    CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/makerbook-api ./cmd/api

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=builder /out/makerbook-api /makerbook-api
ENV MAKERBOOK_API_LISTEN=0.0.0.0:8080
EXPOSE 8080
USER nonroot:nonroot
HEALTHCHECK --interval=10s --timeout=5s --start-period=20s --retries=5 CMD ["/makerbook-api", "--healthcheck"]
ENTRYPOINT ["/makerbook-api"]
