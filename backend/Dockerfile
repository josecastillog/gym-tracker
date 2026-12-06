# syntax=docker/dockerfile:1.7

# Stage 1: Prepare cargo-chef dependency recipe
FROM lukemathwalker/cargo-chef:latest-rust-1-bookworm AS chef
WORKDIR /app

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
RUN cargo chef prepare --recipe-path recipe.json

# Stage 2: Build cached dependencies, then compile release binary
FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --recipe-path recipe.json

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release --bin gym-tracker-api

# Stage 3: Minimal non-root runtime image
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home appuser

WORKDIR /app
COPY --from=builder /app/target/release/gym-tracker-api /usr/local/bin/gym-tracker-api

USER appuser
ENV HOST=0.0.0.0 \
    PORT=8080 \
    LOG_FORMAT=json \
    ALLOWED_HOSTS=*

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/gym-tracker-api"]
CMD ["serve"]
