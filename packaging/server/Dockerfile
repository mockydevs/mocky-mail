# Mocky Mail in the browser: mocky-mail-server and the web build of the
# interface. Build from the repository root:
#
#   docker build -f packaging/server/Dockerfile -t mocky-mail-server .
#
# Base images are pinned to exact versions. Pin them by digest as well
# (`image:tag@sha256:…`) where the build runs (CI, or Renovate/Dependabot
# keeping the digests current): a tag can be moved, a digest can't.
#
# See docs/server.md for the settings it needs (MOCKY_SERVER_MASTER_KEY
# above all).

# --- The interface, built for the browser ----------------------------------
FROM node:24.11.1-bookworm-slim AS web
WORKDIR /src/apps/desktop
COPY apps/desktop/package.json apps/desktop/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY apps/desktop/ ./
RUN npm run build:web

# --- The server -------------------------------------------------------------
FROM rust:1.95.0-bookworm AS server
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p mocky-mail-server \
    && strip target/release/mocky-mail-server

# --- What runs ------------------------------------------------------------
FROM debian:12.12-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tini \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 mocky \
    && useradd --system --uid 10001 --gid mocky --home-dir /data --shell /usr/sbin/nologin mocky \
    && mkdir -p /data /app/web \
    && chown mocky:mocky /data
COPY --from=server /src/target/release/mocky-mail-server /app/mocky-mail-server
COPY --from=web /src/apps/desktop/dist-web/ /app/web/
ENV MOCKY_SERVER_BIND=0.0.0.0:8080 \
    MOCKY_SERVER_DATA=/data \
    MOCKY_SERVER_WEB_DIR=/app/web
USER mocky
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
    CMD ["/bin/bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8080 && printf 'GET /healthz HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q ok <&3"]
ENTRYPOINT ["/usr/bin/tini", "--", "/app/mocky-mail-server"]
CMD ["serve"]
