#!/bin/sh
# FMCP container entrypoint (plan 04, task 6).
#
# First run (no fmcp.toml in the data dir): write a default config that
# listens on all interfaces inside the container and stores the database
# and secret key under the data dir. `fmcp serve` itself creates the data
# dir contents (fmcp.db, secret.key) on boot, so nothing else is seeded
# here. An operator-supplied config is never overwritten.
#
# FMCP_DATA_DIR selects the data directory (default /data).
set -eu

DATA_DIR="${FMCP_DATA_DIR:-/data}"
CONFIG="$DATA_DIR/fmcp.toml"

mkdir -p "$DATA_DIR"

if [ ! -f "$CONFIG" ]; then
    printf 'http_listen = "0.0.0.0:8080"\ndata_dir = "%s"\n' "$DATA_DIR" > "$CONFIG"
    echo "entrypoint: wrote default config $CONFIG"
fi

exec "$@"
