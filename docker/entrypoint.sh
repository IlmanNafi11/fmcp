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
#
# Upgrade path (pre-USER images ran as root): when started as root, the
# entrypoint `chown`s the data dir to the `fmcp` user and drops
# privileges via `su` before exec'ing the server. Started as `fmcp`
# (the image default), it is a plain passthrough. A root-owned volume
# from an older image therefore migrates itself instead of causing a
# crash-loop on `secret.key` (0600, root) / the SQLite WAL.
set -eu

DATA_DIR="${FMCP_DATA_DIR:-/data}"
CONFIG="$DATA_DIR/fmcp.toml"

if [ "$(id -u)" = "0" ]; then
    mkdir -p "$DATA_DIR"
    # Intentionally unconditional on every root start: an operator who
    # starts the container as root is explicitly asking this entrypoint
    # to migrate ownership. `--no-dereference` keeps a planted symlink
    # inside the volume from redirecting the recursive chown outside it.
    chown -R --no-dereference fmcp:fmcp "$DATA_DIR"
    if [ ! -f "$CONFIG" ]; then
        printf 'http_listen = "0.0.0.0:8080"\ndata_dir = "%s"\n' "$DATA_DIR" > "$CONFIG"
        echo "entrypoint: wrote default config $CONFIG"
    fi
    chown fmcp:fmcp "$CONFIG"
    echo "entrypoint: migrated $DATA_DIR ownership to fmcp; dropping privileges"
    exec su fmcp -s /bin/sh -c 'exec "$@"' sh "$@"
fi

mkdir -p "$DATA_DIR"

if [ ! -f "$CONFIG" ]; then
    printf 'http_listen = "0.0.0.0:8080"\ndata_dir = "%s"\n' "$DATA_DIR" > "$CONFIG"
    echo "entrypoint: wrote default config $CONFIG"
fi

exec "$@"
