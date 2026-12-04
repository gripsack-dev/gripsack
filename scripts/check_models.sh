#!/bin/sh
# The `model` gate: TLC over models/*.tla (docs/spec/decisions.md, D-0014).
#
# models/NAME.cfg is the protocol and must pass, deadlock check on.
# models/mutants/NAME-*.cfg plants one defect and must FAIL exactly as its
# `\* expect:` line says: `invariant X` or `property X`. A parse error, another
# violation or a pass fails the gate, so a mutant calibrates one property.
set -eu
jar=${1:?usage: check_models.sh /path/to/tla2tools.jar}
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT HUP INT TERM

# TLC writes states and traces beside what it reads: run it on a private copy.
cp -R "$root/models/." "$work/"

run() {
    module=$(basename "$1" .cfg)
    module=${module%%-*}.tla
    log="$work/$(basename "$1").log"
    status=0
    (cd "$work" && java -Xmx3g -XX:+UseParallelGC -cp "$jar" tlc2.TLC -cleanup -workers auto \
        -metadir "$work/states" -config "$1" "$module") >"$log" 2>&1 || status=$?
}

fail() {
    cat "$log"
    echo "FAIL: $1" >&2
    exit 1
}

for config in "$work"/*.cfg; do
    name=${config#"$work"/}
    run "$name"
    [ "$status" -eq 0 ] && grep -q 'Model checking completed. No error has been found' "$log" \
        || fail "$name must pass"
    echo "pass: $name ($(sed -n 's/^\([0-9]* distinct states\) found.*/\1/p; s/.* \([0-9]* distinct states\) found, 0 states left.*/\1/p' "$log" | tail -1))"
done

mutants=0
for config in "$work"/mutants/*.cfg; do
    name=${config#"$work"/}
    expect=$(sed -n 's/^\\\* expect: //p' "$config")
    kind=${expect%% *}
    what=${expect#* }
    run "$name"
    case "$kind" in
        invariant)
            # Exit 12 is TLC's safety violation. The cfg checks this invariant and no other.
            [ "$status" -eq 12 ] && grep -q "Invariant $what is violated" "$log" \
                && [ "$(grep -c '^INVARIANT' "$config")" -eq 1 ] && grep -qx "INVARIANT $what" "$config" \
                || fail "$name must violate the invariant $what and nothing else"
            ;;
        property)
            # Exit 13 is TLC's liveness violation. The cfg checks this property and no invariant.
            [ "$status" -eq 13 ] && grep -q 'Temporal properties were violated' "$log" \
                && ! grep -q '^INVARIANT' "$config" && grep -qx "PROPERTY $what" "$config" \
                || fail "$name must violate the property $what and nothing else"
            ;;
        *)
            fail "$name has no \`\\* expect: invariant X\` or \`\\* expect: property X\` line"
            ;;
    esac
    echo "rejected: $name ($expect)"
    mutants=$((mutants + 1))
done
[ "$mutants" -gt 0 ] || { echo "FAIL: no mutant configuration found" >&2; exit 1; }
echo "ok: the models pass and $mutants planted defects are rejected"
