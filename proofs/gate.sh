#!/bin/sh
# The `proofs` gate (plan/0056 §7), run at container start in the image
# proofs/Dockerfile builds: regenerate the translation and refuse drift
# against the committed proofs/Extracted/, build the proofs, audit every
# theorem's axioms, then calibrate with mutants that must fail.
#
# Each stage that passes prints its `TAUTEN-PROOFS` result line on stdout
# (tauten docs/ADOPTING.md, "An existing proof gate"), and so do the claimed
# theorems, their total theorems and every killed mutant: `cargo tauten
# proofs` runs this gate (proofs/run.sh) and records proofs/claims.json from
# them. A stage that fails exits before its line, so its claims are not proved.
set -eu
cd "$(dirname "$0")/.."
started="$(date +%s)"
stamp() { echo "[$(( $(date +%s) - started ))s] $*"; }
result() { printf 'TAUTEN-PROOFS {"stage":"%s","status":"ok"}\n' "$1"; }
# The tools' identities, so `--level ship` may reuse a calibration only
# under the same ones (tauten docs/ADOPTING.md, "An existing proof gate").
tool() { printf 'TAUTEN-PROOFS {"tool":"%s","identity":"%s"}\n' "$1" "$(printf '%s' "$2" | tr -d '"\\' | tr '\n' ' ' | sed 's/ *$//')"; }
tool charon "$(charon version)"
tool aeneas "$(aeneas -version)"
tool lean "$(cd proofs && lake env lean --version)"
result tools
# `[gate] try` (proofs/run.sh): one argument, the mutants to calibrate,
# comma-separated; empty calibrates none. Without it, every mutant.
only=""
only_csv=""
if [ "$#" -gt 0 ]; then
    only_csv="$1"
    only="$(printf '%s' "$1" | tr ',' ' ')"
    selected=1
else
    selected=0
fi

stamp "split self-test"
python3 proofs/split.py --self-test

stamp "extract: charon $(charon version) / aeneas $(aeneas -version)"
rm -rf /tmp/gate-extract
sh proofs/extract.sh crates/gripsack-kernel /tmp/gate-extract
result extract

stamp "drift check against proofs/Extracted"
if ! diff -ru proofs/Extracted /tmp/gate-extract; then
    echo "FAIL: proofs/Extracted differs from a fresh translation of crates/gripsack-kernel;" >&2
    echo "      run 'sh proofs/refresh.sh' and commit the result" >&2
    exit 1
fi
result drift

stamp "lake build"
cd proofs
lake build
result build
stamp "axiom audit"
status=0
lake env lean Audit.lean > /tmp/gate-audit.txt 2>&1 || status=$?
cat /tmp/gate-audit.txt
[ "$status" -eq 0 ] || exit "$status"
cd ..
# The claims follow from the audit, the translation and the mutants; a
# claims.toml they do not give is refused before any claim is reported.
python3 scripts/proof_claims.py check /tmp/gate-audit.txt
python3 scripts/proof_claims.py lines /tmp/gate-audit.txt
result audit

cal_mode="${TAUTEN_CALIBRATE:-lean}"
if [ "$cal_mode" = "lean" ]; then
    stamp "in-Lean calibration ($cal_mode)"
    if [ "$selected" -eq 0 ]; then
        python3 proofs/calibrate.py --proofs-dir proofs --proof-lib Kernel --cal-mod Tauten.Calibrate --self-test
        python3 proofs/calibrate.py --proofs-dir proofs --proof-lib Kernel --cal-mod Tauten.Calibrate
    elif [ -n "$only_csv" ]; then
        python3 proofs/calibrate.py --proofs-dir proofs --proof-lib Kernel --cal-mod Tauten.Calibrate --only-mutants "$only_csv"
    fi
else
    stamp "mutant calibration (legacy Rust replay)"
    if [ "$selected" -eq 0 ]; then
        python3 proofs/mutants.py
    elif [ -n "$only" ]; then
        # shellcheck disable=SC2086 # names have no spaces; one argument each
        python3 proofs/mutants.py $only
    fi
fi
result mutants

# Occasionally (PROOF_MUTANT_SELFCHECK=1): the scratch builds above cover only
# the theorem files that can tell a mutant from the kernel; build a sample of
# mutants again over every file and require the same verdicts.
if [ -n "${PROOF_MUTANT_SELFCHECK:-}" ]; then
    stamp "mutant self-check: selective against full builds"
    python3 proofs/mutants.py --self-check
fi

stamp "proofs gate: OK"
