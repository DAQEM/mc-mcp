# Stage 1: Build embedded React 19 + Tailwind v4 SPA
FROM docker.io/library/node:22-alpine AS web-builder
WORKDIR /app/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

# Stage 2: Build single release Rust binary with embedded web/dist
FROM docker.io/library/rust:1-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --release --bin mc-mcp

# Stage 3: Minimal runtime with Java 25 JRE for Vineflower 1.12.0
FROM docker.io/library/eclipse-temurin:25-jre-noble AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --uid 10001 mcmcp \
    && mkdir -p /data \
    && chown -R mcmcp:mcmcp /data

COPY --from=rust-builder /app/target/release/mc-mcp /usr/local/bin/mc-mcp

USER mcmcp
WORKDIR /data
EXPOSE 8080

ENTRYPOINT ["mc-mcp", "serve"]
