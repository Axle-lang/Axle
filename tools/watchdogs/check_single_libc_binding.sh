#!/usr/bin/env bash
# Forbid a `@link_name("sym")` that re-binds a libc/libm symbol
# already declared in the canonical binding modules `ffi/libc/*` /
# `ffi/libm.axle`.
#
# Each foreign symbol gets exactly ONE Axle-side binding; a duplicate
# `@link_name` elsewhere is a parallel contract that drifts on the
# first signature change (consolidation audit E2/E11). Cross-module
# `use std::ffi::libc::…` is the sanctioned way to consume a binding.

set -uo pipefail

ROOT="${1:-$(pwd)}"
STDLIB_AXLE="$ROOT/crates/5-stdlib/axle_stdlib/axle"
CANONICAL_GLOBS=("$STDLIB_AXLE/ffi")

# Extract @link_name("sym") symbols from a file.
syms_of() {
    grep -oE '@link_name\("[^"]+"\)' "$1" 2>/dev/null | sed 's/@link_name("//; s/")//'
}

declare -A canonical
while IFS= read -r file; do
    while IFS= read -r sym; do
        [[ -z "$sym" ]] && continue
        canonical["$sym"]="$file"
    done < <(syms_of "$file")
done < <(find "${CANONICAL_GLOBS[@]}" -name "*.axle" 2>/dev/null)

EXIT=0
while IFS= read -r file; do
    case "$file" in
        "$STDLIB_AXLE"/ffi/*) continue ;;
    esac
    while IFS= read -r sym; do
        [[ -z "$sym" ]] && continue
        # Runtime-internal symbols (axle_* / __axle_*) are not libc
        # bindings — the duplication rule targets foreign libraries.
        case "$sym" in
            axle_*|__axle_*) continue ;;
        esac
        if [[ -n "${canonical[$sym]:-}" ]]; then
            rel_dup="${file#"$ROOT/"}"
            rel_can="${canonical[$sym]#"$ROOT/"}"
            echo "[DUPLICATE BINDING] $rel_dup re-binds \"$sym\" (canonical: $rel_can — use std::ffi::… instead)"
            EXIT=1
        fi
    done < <(syms_of "$file")
done < <(find "$STDLIB_AXLE" -name "*.axle" 2>/dev/null)
# `crates/4-runtime/axle_runtime/axle` is deliberately NOT scanned: the runtime
# library builds independently of the stdlib and cannot `use
# std::ffi::…`, so its libc bindings are structural, not drift.

if [[ $EXIT -eq 0 ]]; then
    echo "OK: every libc/libm symbol has a single Axle-side binding."
fi
exit "$EXIT"
