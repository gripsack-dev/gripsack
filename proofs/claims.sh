#!/bin/sh
# Regenerate proofs/claims.toml (scripts/proof_claims.py) from the axiom
# audit of the committed translation, inside the pinned proofs image, after
# a theorem, a mutant or the kernel changed. The proofs gate refuses a stale
# copy. Then record the claims with `cargo tauten proofs` and commit both.
set -eu
cd "$(dirname "$0")/.."
project="${PROOFS_PROJECT:-gripsack-proofs}"
docker compose -p "$project" --profile proofs build proofs >&2
audit="$(mktemp)"
trap 'rm -f "$audit"' EXIT
docker run --rm --network none "$project-proofs" \
    sh -c 'cd proofs && lake build >&2 && lake env lean Audit.lean' > "$audit"
python3 scripts/proof_claims.py generate "$audit"
python3 scripts/proof_claims.py report "$audit"
