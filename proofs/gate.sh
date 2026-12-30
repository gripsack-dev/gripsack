#!/usr/bin/env bash
# End-to-end proof gate for gripsack-kernel (tauten 2.0, #853):
# Charon + Aeneas extraction drift check, Lean 4 proof build, axiom audit,
# and single-session in-Lean Tauten.Calibrate calibration (in Audit.lean).
#
# Invoked by `cargo-tauten proofs` inside `proofs/Dockerfile`
# (`ghcr.io/tauten-dev/tauten-lean:v2.2.0`).
#   proofs/gate.sh [--update]
set -euo pipefail

cd "$(dirname "$0")/.."
UPDATE="${1:-}"
started="$(date +%s)"
stamp() { echo "[$(( $(date +%s) - started ))s] $*"; }

stamp "split self-test"
python3 proofs/split.py --self-test

stamp "extract: charon $(charon version) / aeneas $(aeneas -version)"
rm -rf /tmp/gate-extract
sh proofs/extract.sh crates/gripsack-kernel /tmp/gate-extract

if [[ "$UPDATE" == "--update" ]]; then
    rm -rf proofs/Extracted
    cp -a /tmp/gate-extract proofs/Extracted
    stamp "updated proofs/Extracted"
else
    stamp "drift check against proofs/Extracted"
    if ! diff -ru proofs/Extracted /tmp/gate-extract; then
        echo "FAIL: proofs/Extracted differs from a fresh translation of crates/gripsack-kernel;" >&2
        echo "      run 'sh proofs/refresh.sh' and commit the result" >&2
        exit 1
    fi
fi

stamp "lake build (Extracted, Kernel, Model, Audit + TautenMachine.Calibrate)"
# Invalidate the persisted Lake build volume (#865) whenever the Lean toolchain
# or lakefile changes, or when GRIPSACK_PROOFS_CLEAN=1 is requested.
(
    cd proofs
    env_stamp=".lake/build/.gripsack-env-stamp"
    want_stamp="$(
        lean --version
        sha256sum lakefile.toml lean-toolchain
    )"
    if [[ "${GRIPSACK_PROOFS_CLEAN:-0}" == "1" ]] \
        || [[ ! -f "$env_stamp" ]] \
        || [[ "$(cat "$env_stamp")" != "$want_stamp" ]]; then
        stamp "resetting Lake build cache (clean or toolchain/lakefile change)"
        find .lake/build -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null || true
        mkdir -p .lake/build
        printf '%s\n' "$want_stamp" > "$env_stamp"
    fi
    # Bound Lean worker concurrency on high-core hosts so parallel mathlib/Aeneas
    # olean loads stay well inside container RAM without swap thrash.
    cpus="$(nproc 2>/dev/null || echo 4)"
    if [[ "$cpus" -gt 6 ]] && command -v taskset >/dev/null 2>&1; then
        taskset -c 0-5 lake build
    else
        lake build
    fi
)

stamp "proofs gate: OK"
