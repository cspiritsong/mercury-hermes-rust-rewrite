#!/usr/bin/env bash
# One turn on one host with the stand-in model. Loopback only.
#   turn.sh <mercury|hermes> <scenario> <output folder>
# Environment: PY (Python 3.14 with the Hermes dependencies), HERMES_SOURCE, HOST_BIN,
#   ENGINE_TEST (the built `sdk_slice_turn` test program, for mercury).
set -uo pipefail
host=$1 scenario=$2 out=$3/$2-$1
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out/model" "$out/profile" "$out/markers"
"$PY" -B "$here/mock_model.py" --script "$here/$scenario.json" --port-file "$out/port" --record-dir "$out/model" \
    2> "$out/model.stderr" &
model=$!
for _ in $(seq 1 100); do [ -s "$out/port" ] && break; sleep 0.1; done
plugin=b2a-fixture
[ "$scenario" = guard-fails ] && plugin=edge-cases
export SLICE_PROFILE=$out/profile SLICE_PLUGIN=$here/../fixtures/$plugin
export SLICE_MODEL_URL=http://127.0.0.1:$(cat "$out/port")/v1 B2A_MARKERS=$out/markers
[ "$scenario" = cancel ] && export SLICE_CANCEL_ON=$out/markers/started
if [ "$host" = mercury ]; then
    export SDK_TOOLS_PATH=$HERMES_SOURCE/hermes_sdk/tools.py HOST_LOG=$out MERCURY_PYTHON_HOST=$here/logged_host.sh
    "$ENGINE_TEST" --exact sdk_slice_turn --nocapture > "$out/turn.txt" 2> "$out/turn.stderr"
else
    timeout 180 "$PY" -B "$here/hermes_turn.py" > "$out/turn.txt" 2> "$out/turn.stderr"
fi
echo "$scenario $host exit=$?"
kill "$model"
wait "$model" 2> /dev/null
exit 0
