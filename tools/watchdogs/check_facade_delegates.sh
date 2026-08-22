#!/usr/bin/env bash
# Forbid an `extern "C" fn` inside a static-façade class when a free fn of
# the same name exists in the same `.axle` file.
#
# A static façade (`Math`, `Console`, …) must DELEGATE to the free
# functions of its module (`fn now() : i64 { return now(); }`) — a
# `extern "C" fn` re-declared inside the class is a second contract for
# the same FFI implementation, and the two drift (consolidation audit
# E3). Handle classes (instance state behind `handle : i64`) are out
# of scope: their methods legitimately cross the boundary themselves.
#
# Detection: inside each `class X { … }` block, an `extern "C" fn NAME`
# whose `NAME` also appears as a top-level `fn NAME` / `extern "C" fn NAME`
# in the same file.
#
# The patterns below are written against the CURRENT spelling of the C
# boundary. When that spelling changed this gate kept passing, because a
# pattern that matches nothing and a tree that violates nothing produce
# the same green — which is what the fixtures under
# `fixtures/facade_delegates/` now tell apart.

set -uo pipefail

ROOT="${1:-$(pwd)}"
STDLIB_AXLE="$ROOT/crates/5-stdlib/axle_stdlib/axle"

# Façades whose delegation rewrite has not landed yet. An entry here
# downgrades the hit to a warning; remove the entry when the class
# delegates (the script then enforces it forever).
KNOWN_VIOLATIONS=()

is_known() {
    local key="$1"
    for k in "${KNOWN_VIOLATIONS[@]}"; do
        if [[ "$k" == "$key" ]]; then return 0; fi
    done
    return 1
}

EXIT=0
WARN=0

while IFS= read -r file; do
    base=$(basename "$file")
    hits=$(awk '
        # Top-level free fns (depth 0 outside any class).
        /^(extern "C" )?fn [A-Za-z_]/ && depth == 0 {
            name = $0
            sub(/^extern "C" /, "", name)
            sub(/^fn /, "", name)
            sub(/\(.*/, "", name)
            free_fns[name] = 1
        }
        /^class [A-Za-z_]/ {
            cls = $2
            sub(/[^A-Za-z0-9_].*/, "", cls)
            in_class = 1
            stateful = 0
            delete pending
        }
        # An instance class (handle slot or constructor) owns real
        # state — its native methods are not façade duplicates.
        in_class && /handle[[:space:]]*:[[:space:]]*i64/ { stateful = 1 }
        in_class && /constructor[[:space:]]*\(/ { stateful = 1 }
        in_class && /extern "C" fn [A-Za-z_]/ {
            name = $0
            sub(/.*extern "C" fn /, "", name)
            sub(/\(.*/, "", name)
            pending[name] = 1
        }
        {
            n = gsub(/{/, "{")
            m = gsub(/}/, "}")
            depth += n - m
            if (in_class && depth == 0) {
                if (!stateful) {
                    for (name in pending) { class_native[cls ":" name] = 1 }
                }
                in_class = 0
            }
        }
        END {
            for (k in class_native) {
                split(k, parts, ":")
                if (parts[2] in free_fns) {
                    print parts[1] ":" parts[2]
                }
            }
        }
    ' "$file")
    [[ -z "$hits" ]] && continue
    while IFS= read -r hit; do
        cls="${hit%%:*}"
        if is_known "$base:$cls"; then
            echo "[WARN — allowlisted façade] $base: class $cls re-declares extern fn ${hit#*:}"
            WARN=1
        else
            echo "[FAÇADE VIOLATION] $base: class $cls re-declares extern fn ${hit#*:} (free fn exists — delegate instead)"
            EXIT=1
        fi
    done <<< "$hits"
done < <(find "$STDLIB_AXLE" -name "*.axle" 2>/dev/null)

if [[ $EXIT -eq 0 ]]; then
    if [[ $WARN -eq 0 ]]; then
        echo "OK: every static façade delegates to its module's free fns."
    else
        echo "OK (with allowlisted façade(s) pending E3)."
    fi
fi
exit "$EXIT"
