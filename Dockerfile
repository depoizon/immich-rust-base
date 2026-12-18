# Multi-stage Dockerfile — Immich Full-Rust (Base Image Nol / Zero-Data)
FROM rust:1.85-bookworm AS builder

WORKDIR /src
RUN rustup target add wasm32-unknown-unknown && \
    cargo install wasm-bindgen-cli --version 0.2.130 --locked

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY public ./public
COPY styles ./styles

RUN cargo run -p immich-xtask -- build-web && \
    cargo build --release -p immich-server

FROM debian:bookworm-slim
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates ffmpeg libheif-examples && \
    rm -rf /var/lib/apt/lists/* && \
    mkdir -p /opt/immich-rust/dist /var/lib/immich-rust /srv/immich-media/library

COPY --from=builder /src/target/release/immich-server /opt/immich-rust/immich-server
COPY --from=builder /src/dist /opt/immich-rust/dist

ENV IMMICH_BIND=0.0.0.0:2283 \
    IMMICH_RUST_DATA=/var/lib/immich-rust \
    IMMICH_LIBRARY_ROOT=/srv/immich-media/library \
    IMMICH_DIST_DIR=/opt/immich-rust/dist

VOLUME ["/var/lib/immich-rust", "/srv/immich-media/library"]
EXPOSE 2283

WORKDIR /opt/immich-rust
CMD ["/opt/immich-rust/immich-server"]
