FROM rust:1-bookworm

# Bun installs, builds and tests the JavaScript packages. Node.js is what most users run them in.
COPY --from=oven/bun:1.5-debian /usr/local/bin/bun /usr/local/bin/
COPY --from=node:24-bookworm-slim /usr/local/bin/node /usr/local/bin/

# An optimized build that keeps overflow checks and debug assertions, with line numbers in backtraces.
ENV DEBIAN_FRONTEND=noninteractive \
    CARGO_PROFILE_DEV_OPT_LEVEL=2 \
    CARGO_PROFILE_DEV_DEBUG=line-tables-only \
    RUST_BACKTRACE=1 \
    RUSTFLAGS="-C force-frame-pointers=yes"

RUN apt-get update && apt-get install -y --no-install-recommends clang gdb jq python3 \
    && rm -rf /var/lib/apt/lists/*
RUN ln -s bun /usr/local/bin/bunx && rustup component add clippy rust-src

COPY . /src
WORKDIR /src

# `lefthook install` runs after an install and needs a git checkout.
RUN git rev-parse --git-dir >/dev/null 2>&1 || git init -q
RUN bun install --frozen-lockfile --filter ./takumi-napi --filter ./takumi-js --filter ./takumi-helpers

RUN cargo fetch --locked && cargo test --locked --no-run
RUN cargo build --locked -p takumi-cli
RUN cd takumi-helpers && bun run build
RUN cd takumi-napi && bun run build --target "$(rustc -vV | sed -n 's/^host: //p')" -- --locked && bun build:js

# The fuzz targets need a nightly toolchain.
RUN rustup toolchain install nightly --profile minimal \
    && cargo install --locked cargo-fuzz \
    && cargo fetch --manifest-path fuzz/Cargo.toml \
    && cargo +nightly fuzz build --fuzz-dir fuzz

ENV CARGO_NET_OFFLINE=true
RUN cargo test --locked --offline -p takumi-core || echo "WARNING: tests failed"
