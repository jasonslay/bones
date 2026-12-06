# syntax=docker/dockerfile:1

FROM rust:alpine AS chef
RUN apk add --no-cache ca-certificates \
    && cargo install cargo-chef --version 0.1.71 --locked
WORKDIR /app

FROM chef AS planner
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
WORKDIR /app
COPY rust-toolchain.toml ./
RUN rustup show
COPY --from=planner /app/recipe.json recipe.json
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo chef cook --release --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo build --release \
    && cargo rustc --release --bin bones -- -C target-feature=+crt-static
COPY web ./web

FROM scratch

COPY --from=builder /app/target/release/bones /app/bones
COPY --from=builder /app/web /app/web
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt

USER 10001
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
ENV BONES_ADDR=0.0.0.0:8080
ENV BONES_WEB_DIR=/app/web
ENV RUST_LOG=bones=info
EXPOSE 8080

CMD ["/app/bones"]