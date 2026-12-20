FROM rust:1.88-alpine AS builder
RUN apk add --no-cache musl-dev pkgconfig gcc
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
RUN cargo build --release && strip target/release/link

FROM alpine:3.21
RUN apk add --no-cache ca-certificates
COPY --from=builder /src/target/release/link /usr/local/bin/link
ENV LINK_BIND=0.0.0.0 \
    LINK_PORT=4312 \
    LINK_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 4312
ENTRYPOINT ["link"]
CMD ["serve"]
