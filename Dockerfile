# syntax=docker/dockerfile:1

# ---- Build ----
FROM rust:1-bookworm AS builder
WORKDIR /app

# Compile dependencies against a dummy main so source edits don't recompile
# the whole dependency graph on every deploy.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
    && printf 'fn main() {}\n' > src/main.rs \
    && cargo build --release \
    && rm -rf src

COPY src ./src
# Bundled icon assets are compiled in with include_bytes!.
COPY assets ./assets
# COPY preserves old mtimes; touch so Cargo definitely rebuilds the crate.
RUN find src -type f -exec touch {} + \
    && cargo build --release

# ---- Runtime ----
FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /app \
    && chown 10001:10001 /app

COPY --from=builder /app/target/release/arc /usr/local/bin/arc

WORKDIR /app
USER 10001:10001

ENV RUST_LOG=info
EXPOSE 8000
CMD ["/usr/local/bin/arc"]
