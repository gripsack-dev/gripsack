#!/bin/sh
# The `proofs` gate (plan/0056 §7), run at container start in the image
# proofs/Dockerfile builds: regenerate the translation and refuse drift
# against the committed proofs/Extracted/, build the proofs, audit every
# theorem's axioms, then calibrate with mutants that must fail.
set -eu
cd "$(dirname "$0")/.."
started="$(date +%s)"
stamp() { echo "[$(( $(date +%s) - started ))s] $*"; }

stamp "extract: charon $(charon version) / aeneas $(aeneas -version)"
rm -rf /tmp/gate-extract
sh proofs/extract.sh crates/gripsack-kernel /tmp/gate-extract

stamp "drift check against proofs/Extracted"
if ! diff -ru proofs/Extracted /tmp/gate-extract; then
    echo "FAIL: proofs/Extracted differs from a fresh translation of crates/gripsack-kernel;" >&2
    echo "      run 'sh proofs/refresh.sh' and commit the result" >&2
    exit 1
fi

stamp "lake build"
cd proofs
lake build
stamp "axiom audit"
lake env lean Audit.lean
cd ..

stamp "mutant calibration"
python3 proofs/mutants.py

# Occasionally (PROOF_MUTANT_SELFCHECK=1): the scratch builds above cover only
# the theorem files that can tell a mutant from the kernel; build a sample of
# mutants again over every file and require the same verdicts.
if [ -n "${PROOF_MUTANT_SELFCHECK:-}" ]; then
    stamp "mutant self-check: selective against full builds"
    python3 proofs/mutants.py --self-check
fi

stamp "proofs gate: OK"
