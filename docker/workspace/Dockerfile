# An organization's workspace (w-354a): the Aspen node, Claude Code, and git.
# The controller starts it with the variables the node enrolls with
# (ASPEN_CONTROLLER, ASPEN_ORG, ASPEN_NODE, ASPEN_ENROLL_TOKEN) and the
# person's volume at ASPEN_DATA (/data).
#
# Build from the repository's root:
#   docker build -f docker/workspace/Dockerfile -t aspen-workspace .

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
RUN cargo build --release -p aspen && strip target/release/aspen

FROM node:22-bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates tini openssh-client \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g @anthropic-ai/claude-code \
 && npm cache clean --force
COPY --from=node /src/target/release/aspen /usr/local/bin/aspen
COPY docker/workspace/entrypoint.sh /usr/local/bin/aspen-workspace
ENV ASPEN_DATA=/data
VOLUME /data
EXPOSE 7420
# tini passes the controller's SIGTERM to the node and reaps what its
# agents leave behind; the node is not written to be process 1.
ENTRYPOINT ["tini", "--", "/usr/local/bin/aspen-workspace"]
