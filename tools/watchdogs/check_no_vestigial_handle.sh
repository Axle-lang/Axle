#!/usr/bin/env bash
# Flag a vestigial `handle : i64` field — a class carrying the handle
# slot without being a real handle class (no constructor and no
# instance method that could populate or read it).
#
# A handle class holds exactly one `handle : i64` field that its
# native factory writes; a static façade carrying the field is dead
# weight that misleads readers into treating it as instance-backed
# (consolidation audit E11/§2.2).

set -uo pipefail

ROOT="${1:-$(pwd)}"
STDLIB_AXLE="$ROOT/crates/5-stdlib/axle_stdlib/axle"

EXIT=0
while IFS= read -r file; do
    hits=$(awk '
        /^class [A-Za-z_]/ {
            cls = $2
            sub(/[^A-Za-z0-9_].*/, "", cls)
            in_class = 1
            has_handle = 0
            has_member = 0
        }
        in_class && /handle[[:space:]]*:[[:space:]]*i64/ { has_handle = 1 }
        in_class && /(constructor[[:space:]]*\(|fn [A-Za-z_])/ { has_member = 1 }
        {
            n = gsub(/{/, "{")
            m = gsub(/}/, "}")
            depth += n - m
            if (in_class && depth == 0) {
                if (has_handle && !has_member) { print cls }
                in_class = 0
            }
        }
    ' "$file")
    [[ -z "$hits" ]] && continue
    rel="${file#"$ROOT/"}"
    while IFS= read -r cls; do
        echo "[VESTIGIAL HANDLE] $rel: class $cls carries handle : i64 with no constructor or method"
        EXIT=1
    done <<< "$hits"
done < <(find "$STDLIB_AXLE" "$ROOT/crates/4-runtime/axle_runtime/axle" -name "*.axle" 2>/dev/null)

if [[ $EXIT -eq 0 ]]; then
    echo "OK: no vestigial handle fields."
fi
exit "$EXIT"
