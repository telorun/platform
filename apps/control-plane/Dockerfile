# syntax=docker/dockerfile:1.7
#
# The control plane's image: one static musl executable and nothing else. It runs as user 65532 with group 0,
# the group the machine's proxy and agent reach its socket by.
#
# Built natively per architecture (the C of aws-lc and SQLite is compiled for the build's own
# machine), with the release-program profile, and by `cargo auditable` so a scan of the image finds the crates.
# TELO_REQUIRE_RELEASE_ROOTS=1 refuses an executable that would trust test root keys or run an unreleased telo; only
# a development or CI build passes 0, to admit the cargo features unreleased-runtime and test-roots. CARGO_FEATURES names cargo features
# to build with, none by default. The whole admitted context is
# copied because cargo reads every workspace member's manifest. Studio's web build is made in the `web` stage from
# the Studio sources the context admits, and embedded as `TELO_CONTROL_PLANE_STUDIO`, so the image's digest covers
# the Studio it serves at `/`.
# The cargo step keeps `/src/target` in a cache mount shared by both images, so a rebuild on one builder compiles only what changed; nothing from it is in the image.
FROM node:24-trixie-slim@sha256:af02d57b57719b9657a45199a79264a9437940cd55b3c7b3fc99615654f124a0 AS web
WORKDIR /platform
RUN corepack enable
COPY . .

# "1" in a release's build: the Studio built here then bundles a telo that says it is the pinned release `X`,
# not `X+unreleased`, which a released control plane does not run.
ARG TELO_RELEASE_BUILD=""
ENV TELO_RELEASE_BUILD=${TELO_RELEASE_BUILD}
# The packages of telo's that Studio links, installed and built in telo's workspace by its own lockfile.
# The kernel is installed and not built: each package's `build` reads two of its sources and their dependency.
RUN set -eu; \
    filters="$(node -p 'const s = require("./apps/studio/package.json"); Object.entries({ ...s.dependencies, ...s.devDependencies }).filter(([, v]) => v.startsWith("link:../../telo/")).map(([n]) => `--filter=${n}...`).join(" ")')"; \
    cd telo; \
    pnpm install --frozen-lockfile $filters --filter=@telorun/kernel; \
    pnpm $filters run build
# Not the root's install scripts: they install the whole of telo and stage the authoring agent's primer.
RUN pnpm install --frozen-lockfile --ignore-scripts --filter "@telorun/studio"
RUN pnpm --filter @telorun/studio build

FROM rust:1.95.0-alpine@sha256:606fd313a0f49743ee2a7bd49a0914bab7deedb12791f3a846a34a4711db7ed2 AS build
ARG TELO_REQUIRE_RELEASE_ROOTS=1
ARG CARGO_FEATURES=
ARG CARGO_AUDITABLE_VERSION=0.7.8
RUN apk add --no-cache musl-dev
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install cargo-auditable --locked --version "$CARGO_AUDITABLE_VERSION"
WORKDIR /src
COPY . .
COPY --from=web /platform/apps/studio/dist /src/studio-web
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-target,target=/src/target,sharing=locked \
    triple="$(uname -m)-unknown-linux-musl" \
 && set -- \
 && if [ -n "$CARGO_FEATURES" ]; then set -- --features "$CARGO_FEATURES"; fi \
 && test -f /src/studio-web/index.html \
 && TELO_REQUIRE_RELEASE_ROOTS="$TELO_REQUIRE_RELEASE_ROOTS" TELO_CONTROL_PLANE_STUDIO=/src/studio-web \
    cargo auditable build --profile release-program --locked -p telo-control-plane --target "$triple" "$@" \
 && install -D -m 0755 "target/$triple/release-program/telo-control-plane" /out/telo-control-plane

FROM scratch AS production
COPY --from=build /out/telo-control-plane /telo-control-plane
COPY apps/control-plane/LICENSE /LICENSE
LABEL org.opencontainers.image.source="https://github.com/telorun/platform" \
      org.opencontainers.image.licenses="LicenseRef-Sustainable-Use"
USER 65532:0
ENTRYPOINT ["/telo-control-plane"]
CMD ["serve"]
