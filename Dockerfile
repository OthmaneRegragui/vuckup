# syntax=docker/dockerfile:1
# check=skip=SecretsUsedInArgOrEnv
# VUCKUP_SECRET_BACKEND only selects keyring vs. encrypted file; it holds no
# secret itself, so the "secrets in ENV" build check is a false positive.

# ── Build ────────────────────────────────────────────────────────────────
FROM rust:bookworm AS builder

# libdbus is needed to link the Linux keyring backend; pkg-config locates it.
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

# Compile dependencies first so source edits do not invalidate the whole build.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src \
    && printf 'fn main() {}\n' > src/main.rs \
    && printf '\n' > src/lib.rs \
    && cargo build --release --locked --bin vuckup \
    && rm -rf src target/release/deps/vuckup-* target/release/vuckup

COPY src ./src
RUN touch src/main.rs src/lib.rs \
    && cargo build --release --locked --bin vuckup

# ── Runtime ──────────────────────────────────────────────────────────────
FROM debian:trixie-slim

# Native dump/restore tools for all three engines, plus curl for HEALTHCHECK.
# Debian trixie ships PostgreSQL 17 and MariaDB 11.4 clients.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libdbus-1-3 \
        mariadb-client \
        postgresql-client \
        sqlite3 \
    && rm -rf /var/lib/apt/lists/*

# Run unprivileged. Named volumes inherit this ownership on first use.
RUN groupadd --gid 10001 vuckup \
    && useradd --uid 10001 --gid vuckup --no-create-home \
        --home-dir /data --shell /usr/sbin/nologin vuckup \
    && mkdir -p /data /backups \
    && chown -R vuckup:vuckup /data /backups

COPY --from=builder /app/target/release/vuckup /usr/local/bin/vuckup

ENV VUCKUP_DATA_DIR=/data \
    VUCKUP_BACKUP_ROOT=/backups \
    VUCKUP_DATABASE_PATH=/data/vuckup.db \
    VUCKUP_SERVER_HOST=0.0.0.0 \
    VUCKUP_SERVER_PORT=8080 \
    VUCKUP_SECRET_BACKEND=file \
    RUST_LOG=info

USER vuckup
WORKDIR /data

VOLUME ["/data", "/backups"]
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${VUCKUP_SERVER_PORT:-8080}/api/health" || exit 1

ENTRYPOINT ["/usr/local/bin/vuckup"]
CMD ["serve"]
