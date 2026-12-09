#!/bin/sh
# The proofs gate from the host: the `[gate] command` of proofs/claims.toml,
# which `cargo tauten proofs` runs from a snapshot of the commit (or the
# working tree with --live). It builds the `proofs` image from that tree and
# runs proofs/gate.sh in it, offline (the image already holds every
# dependency); the gate's TAUTEN-PROOFS lines come through on stdout and
# tauten records proofs/claims.json from them. Commit that file.
#
#   cargo tauten proofs                 # every mutant
#   cargo tauten proofs --level ship    # only the mutants of claims whose inputs changed
set -eu
cd "$(dirname "$0")/.."
project="${PROOFS_PROJECT:-gripsack-proofs}"
docker compose -p "$project" --profile proofs build proofs >&2
# With an argument (tauten's `[gate] try`: the mutants to calibrate,
# comma-separated), the gate calibrates only those.
if [ "$#" -gt 0 ]; then
    exec docker run --rm --network none "$project-proofs" sh proofs/gate.sh "$@"
fi
exec docker run --rm --network none "$project-proofs"
