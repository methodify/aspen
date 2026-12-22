#!/bin/sh
# Start the node as the unprivileged `node` user, with its data and its
# home (Claude Code's sign-in and transcripts) on the person's volume.
set -e
D="${ASPEN_DATA:-/data}"
mkdir -p "$D/home"
LISTEN="${ASPEN_LISTEN:-0.0.0.0:7420}"
if [ "$(id -u)" = 0 ]; then
  # A new volume belongs to root; hand it over once.
  [ "$(stat -c %u "$D")" = "$(id -u node)" ] || chown -R node:node "$D"
  exec setpriv --reuid=node --regid=node --init-groups \
    env HOME="$D/home" ASPEN_DATA="$D" aspen up --headless --listen "$LISTEN" "$@"
fi
exec env HOME="$D/home" ASPEN_DATA="$D" aspen up --headless --listen "$LISTEN" "$@"
