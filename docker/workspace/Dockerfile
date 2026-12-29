# An organization's workspace (w-354a): the Aspen node, Claude Code, and git.
# The controller starts it with the variables the node enrolls with
# (ASPEN_CONTROLLER, ASPEN_ORG, ASPEN_NODE, ASPEN_ENROLL_TOKEN) and the
# person's volume at ASPEN_DATA (/data).
#
# Build from the repository's root:
#   docker build -f docker/workspace/Dockerfile -t aspen-workspace \
#     --build-arg ASPEN_BUILD_COMMIT=$(git rev-parse HEAD) .
#
# The commit is what `aspen --version` says; .git isn't sent to the build.
# To leave Claude Code out, add --build-arg CLAUDE_CODE=none; to choose its
# version, name it there. scripts/workspace-image makes the image of a
# release, with the release's own program in place of the `node` stage.
#
# With Litestream, which restores the node's database at start and copies it
# away while the node runs (docs/SERVICING.md):
#   docker build -f docker/workspace/Dockerfile --target litestream \
#     -t aspen-workspace-litestream .

# The console, embedded in the binary.
FROM node:22-bookworm AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

# The node.
FROM rust:1-bookworm AS node
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY --from=ui /src/ui/dist ui/dist
ARG ASPEN_BUILD_COMMIT=
RUN cargo build --release --locked -p aspen && strip target/release/aspen

# Litestream, pinned to a release and to the checksums it published.
FROM node:22-bookworm AS litestream-bin
ARG LITESTREAM=0.5.21
ARG LITESTREAM_SHA256_AMD64=c6bf22d41d4d33a1b7bdcab72babba74f412d20b3404ac4079dd32902c914cb6
ARG LITESTREAM_SHA256_ARM64=9633042e7586712b44412c8e4326175cb27ffd23f44696a2cea82100685be066
RUN set -e; case "$(dpkg --print-architecture)" in \
      amd64) a=x86_64; sum="$LITESTREAM_SHA256_AMD64" ;; \
      arm64) a=arm64; sum="$LITESTREAM_SHA256_ARM64" ;; \
      *) echo "no Litestream build for this architecture" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/l.tar.gz "https://github.com/benbjohnson/litestream/releases/download/v${LITESTREAM}/litestream-${LITESTREAM}-linux-${a}.tar.gz"; \
    echo "$sum  /tmp/l.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/l.tar.gz -C /usr/local/bin litestream

FROM node:22-bookworm-slim AS workspace
ARG CLAUDE_CODE=latest
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates tini openssh-client \
 && rm -rf /var/lib/apt/lists/* \
 && { [ "$CLAUDE_CODE" = none ] || npm install -g "@anthropic-ai/claude-code@$CLAUDE_CODE"; } \
 && npm cache clean --force
COPY --chmod=755 --from=node /src/target/release/aspen /usr/local/bin/aspen
COPY docker/workspace/entrypoint.sh /usr/local/bin/aspen-workspace
# ASPEN_FROM_IMAGE: the node says that updates come with a new image.
ENV ASPEN_DATA=/data ASPEN_FROM_IMAGE=1
VOLUME /data
EXPOSE 7420
# tini passes the controller's SIGTERM to the node and reaps what its
# agents leave behind; the node is not written to be process 1.
ENTRYPOINT ["tini", "--", "/usr/local/bin/aspen-workspace"]

FROM workspace AS litestream
COPY --from=litestream-bin /usr/local/bin/litestream /usr/local/bin/litestream
# `aspen litestream` starts the node, with Litestream beside it.
ENV ASPEN_DB_DIR=/local ASPEN_LITESTREAM=1 ASPEN_WRAPPER="aspen litestream --"

# The default: the plain image.
FROM workspace
