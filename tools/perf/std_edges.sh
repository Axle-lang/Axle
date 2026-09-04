#!/usr/bin/env bash
# The metric for the no_std work: how many `std`/`alloc` symbols the runtime's
# own object still leaves undefined, and which function names them.
#
# Size is the wrong meter here and reading it wastes days. A staticlib fuses
# its codegen units into one object, so the linker keeps `std`'s own unit —
# and with it the panic hook, the DWARF backtrace reader and the symbol
# demangler — while a single edge remains. Going from 37 edges to 15 moved the
# hello-world binary by nothing at all. Only the last edge pays.
set -euo pipefail
cd "$(dirname "$0")/../.."

ARCHIVE="${1:-target/release/libaxle_stdlib.a}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

[ -f "$ARCHIVE" ] || { echo "std_edges: no archive at $ARCHIVE — build it first" >&2; exit 1; }
( cd "$WORK" && ar x "$(cd - >/dev/null && pwd)/$ARCHIVE" )

# Every object in the archive that is ours or a third-party crate — never
# `std`/`core`/`alloc` themselves, nor the backtrace stack they pull, which are
# the *consequence* being measured and not a cause.
is_rust_lib() {
    case "$1" in
        std-*|core-*|alloc-*|compiler_builtins-*|panic_abort-*|panic_unwind-*) return 0 ;;
        gimli-*|addr2line-*|object-*|miniz_oxide-*|adler2-*|rustc_demangle-*) return 0 ;;
        hashbrown-*|memchr-*) return 0 ;;
        *) return 1 ;;
    esac
}

# Per-object counts. Computed into a file rather than a variable: the listing
# is piped to `sort`, and a pipeline's loop runs in a subshell whose variables
# never come back — a total accumulated there reads as zero and looks like
# success.
COUNTS="$WORK/counts"
: > "$COUNTS"
for obj in "$WORK"/*.o; do
    base="$(basename "$obj")"
    is_rust_lib "$base" && continue
    n="$(nm -u "$obj" 2>/dev/null | grep -cE '_ZN3std' || true)"
    [ "$n" -gt 0 ] || continue
    printf '%s %s\n' "$n" "$(echo "$base" | cut -d- -f1)" >> "$COUNTS"
done

echo "std edges by object (ours and third-party; std/core/alloc excluded)"
awk '{ by[$2] += $1 } END { for (o in by) printf "  %-28s %s\n", o, by[o] }' "$COUNTS" | sort -k2 -rn
echo
awk '{ t += $1 } END { printf "total std edges from non-std objects: %d\n", t }' "$COUNTS"
echo
echo "-- what they name --"
# `|| true` on the grep, and it is load-bearing: the loop is the left side of a
# pipeline, so `set -e` applies inside it, and the first object with no match
# would end the whole listing. It read as "nothing names `std`" — the answer
# this section exists to distinguish from "the section did not run".
for obj in "$WORK"/*.o; do
    base="$(basename "$obj")"
    is_rust_lib "$base" && continue
    nm -uC "$obj" 2>/dev/null | grep -oE 'std::[a-z_]+::[a-z_]+' || true
done | sort | uniq -c | sort -rn | head -16
