# syntax=docker/dockerfile:1
#
# Local-runtime rehearsal as one image, for a VM or container platform behind a
# TLS-terminating proxy (#3299). Build from the repository root with the catalog
# checked out:
#
#   docker build -f docker/host/Dockerfile -t tenkacloud-host .
#   docker run -v tenkacloud-host-data:/data \
#     -p 127.0.0.1:5174:5174 -p 127.0.0.1:5175:5175 tenkacloud-host \
#     --public-admin-origin https://admin.example.com \
#     --public-participant-origin https://play.example.com --behind-proxy
#
# Publish on loopback for a proxy on the same VM; only the proxy may reach these ports. The
# proxy must pass the original Host header (Caddy does by default; nginx needs
# `proxy_set_header Host $host`). State and the organizer key hash live in /data.
# Generate/recover the key in a private exec terminal; it never enters container logs:
# docker exec -it <container> tenkacloud reset --data /data

FROM oven/bun:1.4.4-alpine@sha256:4cf82f5686b196504fe119db3fcd9185b191f82ece82c40680e597228ec6070a AS build
WORKDIR /app
# Manifests first, so the install layer is keyed on the dependency tree. Every
# workspace in package.json needs its manifest for --frozen-lockfile.
COPY package.json bun.lock ./
COPY infrastructure/package.json ./infrastructure/
COPY packages ./packages
COPY apps/application-admin-console/package.json ./apps/application-admin-console/
COPY apps/developer-portal/package.json ./apps/developer-portal/
COPY apps/participant-portal/package.json ./apps/participant-portal/
# --ignore-scripts for the same supply-chain reason as `make install`.
RUN --mount=type=cache,target=/root/.bun/install/cache \
      bun install --frozen-lockfile --ignore-scripts
COPY . .
RUN bun run build:host

FROM rust:1.97.0-slim-bookworm@sha256:6d220bf85c74e842a79da63997af8d2e74455c0b8847d8bb3a5888572334991d AS executable
WORKDIR /app
# The image's own toolchain is the pinned one; it needs no other components here.
ENV RUSTUP_TOOLCHAIN=1.97.0
# Carries the version that problem packs declare compatibility with.
COPY package.json ./
COPY rust ./rust
COPY scripts/problem-pack/catalog-schema.json ./scripts/problem-pack/
COPY packages/coordination-plugin-sdk/src ./packages/coordination-plugin-sdk/src
COPY --from=build /app/node_modules/swagger-ui-dist ./node_modules/swagger-ui-dist
COPY --from=build /app/.tenkacloud ./.tenkacloud
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/rust/target \
      cd rust && TENKACLOUD_ASSETS=/app/.tenkacloud cargo build --release --locked --package tenkacloud \
      && cp target/release/tenkacloud /usr/local/bin/tenkacloud

# The executable carries the interfaces and the catalog. The host reads the system's certificate
# authorities, and the health check needs a client.
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
ARG TENKACLOUD_SOURCE_COMMIT
ARG TENKACLOUD_CATALOG_DIGEST
LABEL org.opencontainers.image.source="https://github.com/susumutomita/TenkaCloud" \
      org.opencontainers.image.revision=$TENKACLOUD_SOURCE_COMMIT \
      io.tenkacloud.catalog.digest=$TENKACLOUD_CATALOG_DIGEST
# The user keeps the ID that earlier images gave to the owner of /data. The host refuses a data
# directory that other users can read.
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --user-group --no-create-home tenkacloud \
    && install --directory --owner tenkacloud --group tenkacloud --mode 700 /data
COPY --from=executable /usr/local/bin/tenkacloud /usr/local/bin/tenkacloud

# The catalog is unpacked into the volume too: an event keeps the edition it was created with, also
# when a later image brings another one.
ENV HOME=/tmp TENKACLOUD_HOME=/data
ENV TENKACLOUD_HOST_REQUIRE_PUBLIC=1
VOLUME ["/data"]
USER tenkacloud
EXPOSE 5174 5175
# Public mode answers /healthz regardless of Host, so the check can use loopback.
HEALTHCHECK --interval=30s --timeout=5s \
  CMD ["curl", "--fail", "--silent", "--output", "/dev/null", "http://127.0.0.1:5175/healthz"]
ENTRYPOINT ["tenkacloud", "start", "--data", "/data"]
