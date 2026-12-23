#!/usr/bin/env bash
# Repeat every comparison in this folder. It needs no credential and no network after the crates are
# fetched. Run it in a container without a network if you can: it runs plugin code.
#
#   MERCURY_SOURCE  the code branch (a clone)
#   HERMES_SOURCE   the Hermes agent at commit ce0bcaef (read only)
#   PY              Python 3.14 with pydantic 2.14.4 and the packages that Hermes imports
#   OUT             a new folder for the results
# The build also needs PYO3_PYTHON, and PYO3_CONFIG_FILE for a standalone Python, as in Mercury's
# build instructions. It must be the same Python as PY.
set -uo pipefail
: "${MERCURY_SOURCE:?}" "${HERMES_SOURCE:?}" "${PY:?}" "${OUT:?}"
here=$(cd "$(dirname "$0")" && pwd)
export HERMES_SOURCE PY PYTHONDONTWRITEBYTECODE=1 PYTHONHASHSEED=0
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$OUT/target}
[ -e "$OUT/results" ] && { echo "$OUT/results exists. Name a new folder."; exit 2; }
R=$OUT/results
mkdir -p "$R" "$OUT/work"
failed=0
note() { echo "$1: exit=$2 (expected $3)"; [ "$2" = "$3" ] || failed=$((failed + 1)); }

(cd "$MERCURY_SOURCE" && cargo build --locked -p mercury-python-host --features sdk-lab) || exit 1
export HOST_BIN=$CARGO_TARGET_DIR/debug/mercury-python-host
sdk() { SDK_TOOLS_PATH=$HERMES_SOURCE/hermes_sdk/tools.py "$HOST_BIN" run "$1"; }
cd "$here/compare" || exit 1

# 1. The generated tables are the output of the generator.
(cd "$here/generator" && cargo build --locked -q && "$CARGO_TARGET_DIR/debug/sdk-generate" \
    --snapshot declarations/hermes_sdk.json --out "$MERCURY_SOURCE/crates/python-host/src/sdk" \
    --report "$R/coverage.json" --check)
note "generated tables" $? 0

# 2. One tool, one guard, on three hosts. Then edge cases, and a third-party plugin.
for host in hermes testhost mercury; do
    for part in main edge; do
        "$PY" -B loaders.py $host $part "$OUT/work" > "$OUT/work/$part-$host.log" 2>&1; note "$part on $host" $? 0
    done
    "$PY" -B packing.py $host "$OUT/work" > "$OUT/work/packing-$host.log" 2>&1; note "packing-list on $host" $? 0
done
cp "$OUT"/work/*.json "$R/"
{ "$PY" -B differences.py main "$R" --expect 17; note "differences, main plugin" $? 0
  "$PY" -B differences.py edge "$R" --expect 22; note "differences, edge cases" $? 0
  "$PY" -B differences.py packing "$R" --expect 0; note "differences, packing-list" $? 0; } > "$R/differences.txt" 2>&1
grep -E '^==|exit=' "$R/differences.txt"
failed=$((failed + $(grep -c 'exit=1' "$R/differences.txt")))

# 3. Declarations of the slice, and a spawn worker.
export B2A_MARKERS=$OUT/work/surface-markers
PYTHONPATH=$HERMES_SOURCE "$PY" -B surface.py > "$R/surface-hermes.json"; note "surface on hermes" $? 0
sdk surface.py > "$R/surface-mercury.json"; note "surface on mercury" $? 0
"$PY" -B same.py "$R/surface-hermes.json" "$R/surface-mercury.json" > "$R/surface.txt"; note "surface, no difference" $? 0
grep '^==' "$R/surface.txt"
sdk spawn_activation.py; note "activation in a spawn worker" $? 0

# 4. All 157 record classes.
export PROBE_DIR=$OUT/work/records
mkdir -p "$PROBE_DIR"
probe() { # side script output
    export PROBE_OUT=$3
    if [ "$1" = hermes ]; then PYTHONPATH=$HERMES_SOURCE "$PY" -B "$2"; else sdk "$2"; fi || { echo "probe failed: $1 $2"; exit 3; }
}
PROBE_MODE=list probe hermes compare.py list.json
PROBE_MODE=plan probe hermes compare.py plan.json
for side in hermes mercury; do
    for mode in meta construct neutral; do PROBE_MODE=$mode probe $side compare.py $mode-$side.json; done
    probe $side structure.py structure-$side.json
    probe $side checks6.py checks-$side.json
    COPY_MODE=dump COPY_BLOBS=$PROBE_DIR/blobs-$side.json probe $side copying.py copy-$side.json
done
COPY_MODE=load COPY_OTHER=$PROBE_DIR/blobs-mercury.json probe hermes copying.py cross-hermes.json
COPY_MODE=load COPY_OTHER=$PROBE_DIR/blobs-hermes.json probe mercury copying.py cross-mercury.json
"$PY" -B judge.py "$PROBE_DIR" "$R/coverage.json" > "$R/records.txt"; note "records, docstrings differ" $? 1
"$PY" -B judge2.py "$PROBE_DIR" "$R/coverage.json" > "$R/structure.txt"; note "structure, docstrings differ" $? 1
grep -h '^==' "$R/records.txt" "$R/structure.txt"
PYTHONPATH=$HERMES_SOURCE "$PY" -B residuals.py > "$PROBE_DIR/residuals-hermes.json"
sdk residuals.py > "$PROBE_DIR/residuals-mercury.json"
"$PY" -B same.py "$PROBE_DIR/residuals-hermes.json" "$PROBE_DIR/residuals-mercury.json" > "$R/residuals.txt"
note "known residual differences" $? 1
grep -h '^==' "$R/residuals.txt"
cp "$PROBE_DIR"/structure-*.json "$OUT/work/"
cp "$R"/surface-*.json "$OUT/work/"
"$PY" -B changed_text.py "$OUT/work" > "$R/CHANGED-TEXT.md"; note "list of changed text" $? 0

# 5. Real agent turns with a stand-in model, on both agents.
if [ -z "${SKIP_TURNS:-}" ]; then
    engine=$OUT/engine-source
    git clone -q --shared "$MERCURY_SOURCE" "$engine"
    cp "$here/engine/sdk_slice_turn.rs" "$engine/crates/engine/tests/"
    ENGINE_TEST=$(cd "$engine" && cargo test --locked -p mercury-engine --test sdk_slice_turn --no-run --message-format=json \
        2> "$OUT/work/engine-build.log" | "$PY" -B "$here/engine/test_program.py" sdk_slice_turn)
    export ENGINE_TEST
    for scenario in guard cancel guard-fails; do
        for host in hermes mercury; do bash "$here/engine/turn.sh" $host $scenario "$OUT/work/turns"; done
    done
    "$PY" -B "$here/engine/assess_turns.py" "$OUT/work/turns" > "$R/turns.txt"; note "agent turns" $? 0
    grep -E '  (ok|FAIL)|^failures' "$R/turns.txt"
fi
echo "steps with an unexpected result: $failed"
exit "$failed"
