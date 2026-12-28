#!/bin/sh
# Touch only files whose SHA-256 changed since the last recorded snapshot in a
# BuildKit target cache mount (#865).
#
# Cargo fingerprints local crates by source mtime, while BuildKit COPY layers
# can preserve older mtimes across branch switches. Recording per-file SHA-256
# digests inside the target cache mount guarantees:
# - Unchanged crates reuse cached artifacts across single-crate edits and
#   across `test` -> `bin`, avoiding redundant workspace recompilation.
# - Any added, modified, or deleted file (or any changed trigger file such as
#   Cargo.toml / Cargo.lock / tauten.v2.toml) has its mtime bumped to `now`
#   (> any cached artifact mtime), so switching to an older commit never reuses
#   stale artifacts.
#
# Usage:
#   touch_changed.sh --prepare STAMP [--trigger FILE...] -- PATH [PATH...]
#   touch_changed.sh --commit STAMP [EXTRA_STAMP...]
set -eu

mode="${1:?usage: touch_changed.sh --prepare|--commit ...}"
shift

case "$mode" in
    --commit)
        stamp="${1:?missing stamp path}"
        shift
        next="${stamp}.next"
        [ -f "$next" ] || { echo "touch_changed: missing $next" >&2; exit 1; }
        for extra in "$@"; do
            mkdir -p "$(dirname "$extra")"
            cp "$next" "$extra"
        done
        mv "$next" "$stamp"
        ;;
    --prepare)
        stamp="${1:?missing stamp path}"
        shift
        triggers=""
        while [ "$#" -gt 0 ]; do
            case "$1" in
                --trigger)
                    shift
                    [ "$#" -gt 0 ] || { echo "touch_changed: --trigger needs a path" >&2; exit 1; }
                    triggers="${triggers}${triggers:+
}$1"
                    shift
                    ;;
                --)
                    shift
                    break
                    ;;
                *)
                    break
                    ;;
            esac
        done
        [ "$#" -gt 0 ] || { echo "touch_changed: missing target paths" >&2; exit 1; }

        mkdir -p "$(dirname "$stamp")"
        next="${stamp}.next"
        : > "$next"

        if [ -n "$triggers" ]; then
            printf '%s\n' "$triggers" | while IFS= read -r trig; do
                if [ -f "$trig" ]; then
                    sha256sum "$trig" | awk '{print "T " $1 " " substr($0, index($0, $2))}'
                fi
            done | LC_ALL=C sort >> "$next"
        fi

        find "$@" -type f -exec sha256sum {} + \
            | awk '{print "F " $1 " " substr($0, index($0, $2))}' \
            | LC_ALL=C sort >> "$next"

        touch_all() {
            find "$@" -type f -exec touch {} +
        }

        if [ ! -f "$stamp" ]; then
            touch_all "$@"
            exit 0
        fi

        if cmp -s "$stamp" "$next"; then
            exit 0
        fi

        # Compare old ($stamp) and new ($next) snapshots.
        # - Any changed/added/deleted trigger ("T") touches all target paths.
        # - Any changed/added target file ("F") touches that file.
        # - Any deleted target file ("F") touches the enclosing Cargo.toml.
        actions="$(awk '
            NR == FNR {
                kind = $1
                hash = $2
                path = $0
                sub(/^[TF] [^ ]+ /, "", path)
                old_kind[path] = kind
                old_hash[path] = hash
                next
            }
            {
                kind = $1
                hash = $2
                path = $0
                sub(/^[TF] [^ ]+ /, "", path)
                seen[path] = 1
                if (!(path in old_hash) || old_hash[path] != hash || old_kind[path] != kind) {
                    if (kind == "T") {
                        touch_all = 1
                    } else {
                        changed[path] = 1
                    }
                }
            }
            END {
                for (path in old_hash) {
                    if (!(path in seen)) {
                        if (old_kind[path] == "T") {
                            touch_all = 1
                        } else {
                            deleted[path] = 1
                        }
                    }
                }
                if (touch_all) {
                    print "ALL"
                } else {
                    for (path in changed) {
                        print "TOUCH " path
                    }
                    for (path in deleted) {
                        print "DEL " path
                    }
                }
            }
        ' "$stamp" "$next")"

        if printf '%s\n' "$actions" | grep -qx 'ALL'; then
            touch_all "$@"
            exit 0
        fi

        printf '%s\n' "$actions" | while IFS= read -r line; do
            case "$line" in
                "TOUCH "*)
                    path="${line#TOUCH }"
                    if [ -f "$path" ]; then
                        touch "$path"
                    fi
                    ;;
                "DEL "*)
                    path="${line#DEL }"
                    dir="$(dirname "$path")"
                    while :; do
                        if [ -f "$dir/Cargo.toml" ]; then
                            touch "$dir/Cargo.toml"
                            break
                        fi
                        parent="$(dirname "$dir")"
                        [ "$parent" = "$dir" ] && break
                        dir="$parent"
                    done
                    ;;
            esac
        done
        ;;
    *)
        echo "touch_changed: unknown mode $mode" >&2
        exit 1
        ;;
esac
