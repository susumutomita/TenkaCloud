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

FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS executable
WORKDIR /app
# The image's own toolchain is the pinned one; it needs no other components here.
ENV RUSTUP_TOOLCHAIN=1.100.1
# The C library is linked in, as in a release: AWS Lambda has another one than this image. The
# interfaces are Rust as well and run in the browser as WebAssembly.
RUN apt-get update \
    && apt-get install --yes --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown "$(uname -m)-unknown-linux-musl"
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/rust/target \
    --mount=type=cache,target=/app/.tenkacloud/parts \
      cd rust \
      && cargo run --locked --package tenkacloud-build -- interfaces \
      && TENKACLOUD_ASSETS=/app/.tenkacloud cargo build --release --locked --package tenkacloud \
        --target "$(uname -m)-unknown-linux-musl" \
      && cp "target/$(uname -m)-unknown-linux-musl/release/tenkacloud" /usr/local/bin/tenkacloud

# Only the executable, for `make deploy` on a machine that runs no Linux:
#   docker build -f docker/host/Dockerfile --target file --output .cache/linux .
FROM scratch AS file
COPY --from=executable /usr/local/bin/tenkacloud /tenkacloud

# The executable carries the interfaces and the catalog. The host reads the system's certificate
# authorities, and the health check needs a client.
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
ARG TENKACLOUD_SOURCE_COMMIT
LABEL org.opencontainers.image.source="https://github.com/susumutomita/TenkaCloud" \
      org.opencontainers.image.revision=$TENKACLOUD_SOURCE_COMMIT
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
