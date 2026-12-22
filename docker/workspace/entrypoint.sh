#!/bin/sh
# Start the node as the unprivileged `node` user, with its data and its
# home (Claude Code's sign-in and transcripts) on the person's volume.
set -e
D="${ASPEN_DATA:-/data}"
mkdir -p "$D/home"
# The databases' own folder, when the volume can't hold them (a share).
[ -z "$ASPEN_DB_DIR" ] || mkdir -p "$ASPEN_DB_DIR"
# ASPEN_WRAPPER is a command that starts the node inside it, as the node's
# user (the Litestream image sets it); empty in the plain image.
LISTEN="${ASPEN_LISTEN:-0.0.0.0:7420}"
if [ "$(id -u)" = 0 ]; then
  # A new volume belongs to root; hand it over once.
  [ "$(stat -c %u "$D")" = "$(id -u node)" ] || chown -R node:node "$D"
  [ -z "$ASPEN_DB_DIR" ] || chown -R node:node "$ASPEN_DB_DIR"
  exec setpriv --reuid=node --regid=node --init-groups \
    env HOME="$D/home" ASPEN_DATA="$D" $ASPEN_WRAPPER aspen up --headless --listen "$LISTEN" "$@"
fi
exec env HOME="$D/home" ASPEN_DATA="$D" $ASPEN_WRAPPER aspen up --headless --listen "$LISTEN" "$@"
