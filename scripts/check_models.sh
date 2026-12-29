#!/bin/sh
# The `model` gate: TLC over models/*.tla (docs/spec/decisions.md, D-0014).
#
# models/NAME.cfg is the protocol and must pass, deadlock check on.
# models/mutants/NAME-*.cfg plants one defect and must FAIL exactly as its
# `\* expect:` line says: `invariant X` or `property X`. A parse error, another
# violation or a pass fails the gate, so a mutant calibrates one property.
#
# Runs TLC configurations concurrently in isolated `-metadir` directories (#865),
# then validates every exit status and log in deterministic order.
set -eu
jar=${1:?usage: check_models.sh /path/to/tla2tools.jar}
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT HUP INT TERM

# TLC writes states and traces beside what it reads: run it on a private copy.
cp -R "$root/models/." "$work/"

cpus=$(nproc 2>/dev/null || echo 4)
max_jobs=${TLC_MAX_JOBS:-4}
if [ "$cpus" -lt "$max_jobs" ]; then
    max_jobs=$cpus
fi
[ "$max_jobs" -ge 1 ] || max_jobs=1

idx=0
running=0

launch() {
    cfg=$1
    heap=$2
    workers=$3
    id=$4
    module=$(basename "$cfg" .cfg)
    module=${module%%-*}.tla
    log="$work/tlc-$id.log"
    status_file="$work/tlc-$id.status"
    metadir="$work/states-$id"
    tmpdir="$work/tmp-$id"
    mkdir -p "$metadir" "$tmpdir"
    (
        cd "$work"
        s=0
        TMPDIR="$tmpdir" java "-Djava.io.tmpdir=$tmpdir" "-Xmx${heap}" -XX:+UseParallelGC -cp "$jar" tlc2.TLC \
            -cleanup -workers "$workers" \
            -metadir "$metadir" -config "$cfg" "$module" >"$log" 2>&1 || s=$?
        printf '%s\n' "$s" >"$status_file"
    ) &
    running=$((running + 1))
    if [ "$running" -ge "$max_jobs" ]; then
        wait
        running=0
    fi
}

fail() {
    cat "$log"
    echo "FAIL: $1" >&2
    exit 1
}

# Launch all passing protocol configs and mutant configs in parallel, recording
# each config's assigned job id so results are validated in sorted order.
jobs_list="$work/jobs.list"
: > "$jobs_list"

for config in "$work"/*.cfg; do
    name=${config#"$work"/}
    idx=$((idx + 1))
    printf 'pass %s %s\n' "$idx" "$name" >> "$jobs_list"
    launch "$name" 2g 4 "$idx"
done

for config in "$work"/mutants/*.cfg; do
    name=${config#"$work"/}
    idx=$((idx + 1))
    printf 'mutant %s %s\n' "$idx" "$name" >> "$jobs_list"
    launch "$name" 1g 2 "$idx"
done

wait

mutants=0
while read -r role id name; do
    log="$work/tlc-$id.log"
    status=$(cat "$work/tlc-$id.status")
    config="$work/$name"
    case "$role" in
        pass)
            [ "$status" -eq 0 ] && grep -q 'Model checking completed. No error has been found' "$log" \
                || fail "$name must pass"
            echo "pass: $name ($(sed -n 's/^\([0-9]* distinct states\) found.*/\1/p; s/.* \([0-9]* distinct states\) found, 0 states left.*/\1/p' "$log" | tail -1))"
            ;;
        mutant)
            expect=$(sed -n 's/^\\\* expect: //p' "$config")
            kind=${expect%% *}
            what=${expect#* }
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
            ;;
    esac
done < "$jobs_list"

[ "$mutants" -gt 0 ] || { echo "FAIL: no mutant configuration found" >&2; exit 1; }
echo "ok: the models pass and $mutants planted defects are rejected"
