#!/usr/bin/env bash
# The plugin host that the engine starts, with a copy of both protocol directions in HOST_LOG.
if [ "${1:-}" = serve ]; then
    tee -a "$HOST_LOG/to-host.jsonl" | "$HOST_BIN" "$@" | tee -a "$HOST_LOG/from-host.jsonl"
    exit "${PIPESTATUS[1]}"
fi
exec "$HOST_BIN" "$@"
