# syntax=docker/dockerfile:1

FROM rust:1.90-slim-bookworm AS builder

WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        cmake \
        make \
        pkg-config \
        g++ \
        zlib1g-dev \
        libopus-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY static ./static

RUN cargo build --release --locked --bin zalo-rs \
    && strip /src/target/release/zalo-rs

# Gói nhị phân cho add-on loader (kho riêng): image.yml xuất stage này ra tệp (--output type=local) rồi gắn vào GitHub Release
# dưới tên zalo-rs-linux-<amd64|arm64>.tar.gz. Không ảnh hưởng image chạy (stage cuối vẫn là runtime).
FROM scratch AS binary
COPY --from=builder /src/target/release/zalo-rs /zalo-rs
COPY docker/entrypoint.sh /entrypoint.sh

FROM debian:bookworm-slim AS runtime

ARG APP_VERSION=""

LABEL org.opencontainers.image.source="https://github.com/TriTue2011/zalo-rs" \
      org.opencontainers.image.title="zalo-rs" \
      org.opencontainers.image.description="Gateway Zalo viết bằng Rust chạy nền, API HTTP/SSE cho Home Assistant và giao diện web nhúng" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${APP_VERSION}"

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        ffmpeg \
        jq \
        libopus0 \
        util-linux \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --system --gid 10001 zalo \
    && useradd --system --uid 10001 --gid 10001 --home-dir /data --shell /usr/sbin/nologin zalo \
    && mkdir -p /data \
    && chown 10001:10001 /data \
    && chmod 0700 /data

COPY --from=builder /src/target/release/zalo-rs /usr/local/bin/zalo-rs
COPY docker/entrypoint.sh /usr/local/bin/zalo-rs-entrypoint
RUN chmod 0755 /usr/local/bin/zalo-rs /usr/local/bin/zalo-rs-entrypoint

ENV ZALO_PC_HOST=0.0.0.0 \
    ZALO_PC_PORT=8080 \
    ZALO_PC_DATA_DIR=/data \
    MALLOC_ARENA_MAX=2 \
    ZALO_PC_VERSION=${APP_VERSION}

# Không đặt USER: khởi động bằng root để entrypoint chown thư mục dữ liệu rồi hạ quyền xuống zalo (10001) — như docker-entrypoint.py của bản Python.
WORKDIR /data

VOLUME ["/data"]
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${ZALO_PC_PORT:-8080}/api/app/status" >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/zalo-rs-entrypoint"]
CMD ["serve"]
