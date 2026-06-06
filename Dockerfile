FROM node:20-bookworm-slim AS web-builder
WORKDIR /app/web

COPY web/package.json web/package-lock.json ./
RUN npm ci

COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS rust-builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
COPY --from=web-builder /app/web/dist ./web/dist

RUN cargo build --release

FROM debian:bookworm-slim AS runtime
WORKDIR /app

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=rust-builder /app/target/release/aione-cli /usr/local/bin/aione-cli

ENV AIONE_HOST=0.0.0.0
ENV AIONE_PORT=37891

EXPOSE 37891

ENTRYPOINT ["aione-cli"]
CMD ["serve", "--host", "0.0.0.0", "--port", "37891"]
