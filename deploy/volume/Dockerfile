# Build this file with the repository root as the Docker context.
FROM rust:1-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
RUN cargo build --release --locked && strip target/release/mlink

FROM caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0 AS edge
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tini util-linux && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 10001 link && useradd -u 10001 -g link -d /tmp -s /usr/sbin/nologin link
COPY --from=builder /src/target/release/mlink /usr/local/bin/mlink
COPY --from=edge /usr/bin/caddy /usr/local/bin/caddy
COPY deploy/volume/Caddyfile /etc/caddy/Caddyfile
COPY --chmod=0755 deploy/volume/start /usr/local/bin/link-host
ENV LINK_BIND=127.0.0.1 LINK_PORT=4312 LINK_TRUSTED_PROXIES=127.0.0.1 \
    LINK_DATA_DIR=/data/profile HOME=/tmp PORT=8080
EXPOSE 8080
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/link-host"]
CMD ["serve"]
