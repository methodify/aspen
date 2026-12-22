#!/bin/sh
# Run a command (the node) with its database restored first and copied away
# while it runs (w-1663). The entrypoint calls this as the node's user, so
# every file Litestream makes is the node's to write.
#
# ASPEN_LITESTREAM_URL says where the copies go, for example
# abs://<account>@<container> or s3://<bucket>. Each workspace gets a folder
# of its own there, <organization>/<node>: two nodes that copy to one place
# spoil the copy.
set -e
stop() { echo "aspen-litestream: $*" >&2; exit 1; }
[ -n "$ASPEN_LITESTREAM_URL" ] || stop "set ASPEN_LITESTREAM_URL to where the database is copied"
[ -n "$ASPEN_ORG" ] && [ -n "$ASPEN_NODE" ] || stop "ASPEN_ORG and ASPEN_NODE name this workspace's copy; set both"
DB="$ASPEN_DB_DIR/bus.db"
COPY="${ASPEN_LITESTREAM_URL%/}/$ASPEN_ORG/$ASPEN_NODE"

# A restore that fails ends the start here. The node must not come up empty
# and have that copied over the good copy. A container started again with its
# disk still has the database, which is newer than the copy.
litestream restore -if-db-not-exists -if-replica-exists -o "$DB" "$COPY" ||
  stop "the database wasn't restored, so the node was not started"

# No copy is right on a first start only. A workspace that has joined its
# organization had a database, so its copy is missing or the address is wrong.
if [ ! -e "$DB" ] && [ -e "$ASPEN_DATA/mesh.json" ] && [ "$ASPEN_START_EMPTY" != 1 ]; then
  stop "this workspace has run before, but no copy of its database was found, so the node was not started. Check ASPEN_LITESTREAM_URL. To start with an empty database, set ASPEN_START_EMPTY=1 for one start"
fi

# Litestream takes the command as one string: quote each word. The storage
# keys stay with Litestream, out of the environment the agents get.
CMD="env -u LITESTREAM_AZURE_ACCOUNT_KEY -u LITESTREAM_ACCESS_KEY_ID -u LITESTREAM_SECRET_ACCESS_KEY -u AWS_ACCESS_KEY_ID -u AWS_SECRET_ACCESS_KEY"
for a in "$@"; do
  CMD="$CMD '$(printf %s "$a" | sed "s/'/'\\\\''/g")'"
done
# On a stop, Litestream passes the signal to the node, waits for it to end,
# then sends the last changes.
exec litestream replicate -exec "$CMD" "$DB" "$COPY"
