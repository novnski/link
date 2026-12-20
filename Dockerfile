FROM rust:1-slim-bookworm AS builder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential pkg-config ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
RUN cargo build --release --locked && strip target/release/mlink

# Use glibc so the runtime's malloc_trim releases idle QuickJS pages.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 10001 link && useradd -u 10001 -g link -d /data -s /usr/sbin/nologin link \
    && install -o link -g link -d -m 0700 /data
COPY --from=builder /src/target/release/mlink /usr/local/bin/mlink
ENV LINK_BIND=0.0.0.0 \
    LINK_PORT=4312 \
    LINK_DATA_DIR=/data
VOLUME ["/data"]
USER 10001:10001
EXPOSE 4312
ENTRYPOINT ["mlink"]
CMD ["serve"]
