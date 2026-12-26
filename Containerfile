# The server image: one static binary on an empty base, serving the web app's
# static build at / next to the API (design §13, §15). And the backup
# manager's, from the same build.
#   podman build -t exchequer-server .
#   podman build --target backup-manager -t exchequer-backup-manager .
# Runs as an unprivileged user; configure it with the env vars in
# deploy/examples/exchequer-server.container. The version comes from git tags:
#   podman build --build-arg EXCHEQUER_VERSION="$(deploy/version)" -t exchequer-server .
# It's only set in the last layer, read when the server runs: a release stamps
# the image CI already built (deploy/version.Containerfile), nothing rebuilt.

# Base images are pinned by digest, so CI's layer cache stays valid until
# Dependabot proposes a new one.
FROM docker.io/library/node:26-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund --loglevel=error
COPY web/ ./
RUN npm run build

# Rust, plus ring's C and assembly (TLS for remote AI, built with the gcc and
# musl headers below) and OpenSSL for passkeys (webauthn-rs), compiled from
# source and linked in statically (perl and make build it). On Alpine the host target is musl, whose standard
# library ships with the image (nothing to download), and musl binaries are
# static by default. TLS roots are compiled in (webpki-roots): the image has
# no certificate store. sqlx checks queries against the committed cache in
# server/.sqlx, no database needed.
FROM docker.io/library/rust:1.100-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS chef
RUN apk add --no-cache gcc musl-dev make perl
RUN cargo install cargo-chef --version 0.1.78 --locked
WORKDIR /src/server
ENV SQLX_OFFLINE=true

# The dependencies, from Cargo.toml and Cargo.lock alone (cargo-chef's
# "recipe"), so the layer that compiles them is reused, locally and from CI's
# layer cache, until those change.
FROM chef AS plan
COPY server/ ./
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=plan /src/server/recipe.json recipe.json
RUN cargo chef cook --release --locked -p server -p backup-manager --recipe-path recipe.json
COPY server/ ./
RUN cargo build --release --locked -p server -p backup-manager \
    && cp target/release/exchequer-server target/release/exchequer-backup-manager /

# The backup manager (design §14.2) on the postgres image, for its pg_dump and
# pg_restore: the same major version as the database's, or newer.
FROM docker.io/library/postgres:17 AS backup-manager
COPY --from=build /exchequer-backup-manager /usr/local/bin/
ARG EXCHEQUER_VERSIONS=""
ENV EXCHEQUER_VERSIONS=${EXCHEQUER_VERSIONS}
EXPOSE 7439
HEALTHCHECK --interval=30s --timeout=15s --retries=3 \
    CMD ["exchequer-backup-manager", "healthcheck"]
ENTRYPOINT []
CMD ["exchequer-backup-manager"]

FROM scratch
COPY --from=build /exchequer-server /exchequer-server
COPY --from=web /src/web/build /web
USER 65532:65532
ENV EXCHEQUER_BIND=0.0.0.0:7438 EXCHEQUER_WEB_DIR=/web
ARG EXCHEQUER_VERSION=0.0.0-dev
ENV EXCHEQUER_VERSION=${EXCHEQUER_VERSION}
# Which releases work with each version of the database (deploy/versions).
ARG EXCHEQUER_VERSIONS=""
ENV EXCHEQUER_VERSIONS=${EXCHEQUER_VERSIONS}
EXPOSE 7438
# The image has no shell, so the binary checks.
HEALTHCHECK --interval=30s --timeout=10s --start-period=60s --retries=3 \
    CMD ["/exchequer-server", "healthcheck"]
ENTRYPOINT ["/exchequer-server"]
