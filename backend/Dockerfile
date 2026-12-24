# Multi-stage build for ghostpost-backend.
# Base image digests are pinned (multi-arch; do not hard-code --platform).

# rust:1.88-bookworm supplies rustup; rust-toolchain.toml selects the compiler.
# Digest: sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0
FROM rust:1.88-bookworm@sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0 AS builder-base

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /build

COPY rust-toolchain.toml ./
RUN rustup set profile minimal && rustc --version

# Keep the registry and compiled dependencies in a layer: CI exports layers,
# not cache mounts. Only the toolchain, manifests and lockfile key this build.
FROM builder-base AS dependencies
COPY Cargo.toml Cargo.lock ./
COPY crates/scan-text/Cargo.toml crates/scan-text/
COPY crates/scan-policy/Cargo.toml crates/scan-policy/
COPY crates/scan-jev/Cargo.toml crates/scan-jev/

# Cargo needs workspace targets to resolve features. Discard their artifacts
# so even a checkout with older timestamps must compile the real sources.
RUN set -eu; \
    mkdir src; touch src/lib.rs src/main.rs; \
    for crate in crates/*; do mkdir "$crate/src"; touch "$crate/src/lib.rs"; done; \
    cargo build --locked --release --lib; \
    cargo clean --release -p ghostpost-backend -p scan-text -p scan-policy -p scan-jev; \
    rm -r src crates/*/src

# Both builds consume exactly the same application inputs.
FROM scratch AS source
COPY Cargo.toml Cargo.lock build.rs /
COPY .sqlx/ /.sqlx/
COPY migrations/ /migrations/
COPY crates/ /crates/
COPY src/ /src/

FROM dependencies AS ci-builder
COPY --from=source / ./
RUN cargo build --frozen --release --bin ghostpost-backend

# Local builds skip the CI dependency stage. Keep Cargo's per-crate cache
# across manifest changes and serialize concurrent Compose builds using it.
FROM builder-base AS local-builder
COPY --from=source / ./
ARG TARGETARCH
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=ghostpost-release-${TARGETARCH},target=/build/target,sharing=locked <<'EOF'
#!/bin/bash
set -euo pipefail

# Cargo checks mtimes, but a checkout can restore older files. Invalidate only
# packages whose inputs changed, including embedded migrations and SQLx data.
refresh_package() {
    local package=$1 stamp=target/$1.inputs
    shift
    tar --sort=name --mtime=@0 -cf - "$@" | sha256sum > "$stamp.new"
    if [[ -f "$stamp" ]] && ! cmp -s "$stamp" "$stamp.new"; then
        cargo clean --locked --release -p "$package"
    fi
    mv "$stamp.new" "$stamp"
}
for crate in crates/*; do
    refresh_package "${crate##*/}" "$crate/src"
done
refresh_package ghostpost-backend src build.rs migrations .sqlx

cargo build --locked --release --bin ghostpost-backend
cp target/release/ghostpost-backend /build/ghostpost-backend
EOF

# debian:bookworm-slim multi-arch
# Digest: sha256:7b140f374b289a7c2befc338f42ebe6441b7ea838a042bbd5acbfca6ec875818
FROM debian:bookworm-slim@sha256:7b140f374b289a7c2befc338f42ebe6441b7ea838a042bbd5acbfca6ec875818 AS runtime-base

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl dumb-init \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 ghostpost \
    && useradd --system --uid 10001 --gid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin ghostpost \
    && install -d -o 10001 -g 10001 -m 0700 /var/spool/ghostpost

ENV BIND_ADDR=0.0.0.0:8080
EXPOSE 8080

USER 10001:10001

ENTRYPOINT ["/usr/bin/dumb-init", "--", "/usr/local/bin/ghostpost-backend"]
CMD ["serve", "--role", "all"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/health/live || exit 1

FROM runtime-base AS runtime-ci
COPY --from=ci-builder --chmod=0555 /build/target/release/ghostpost-backend /usr/local/bin/ghostpost-backend

# Default for docker build and both local Compose services.
FROM runtime-base AS runtime
COPY --from=local-builder --chmod=0555 /build/ghostpost-backend /usr/local/bin/ghostpost-backend
