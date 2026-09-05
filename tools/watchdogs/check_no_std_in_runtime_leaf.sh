#!/usr/bin/env bash
# The runtime leaf names no `std` entry point — the ratchet that keeps the
# binary floor where the weaning put it.
#
# A staticlib built with LTO fuses its codegen units into one object, so the
# linker's choice is all-or-nothing: one undefined `std` symbol in
# `axle_runtime`'s object pulls `std`'s own unit into every program, and with
# it the panic hook, the DWARF backtrace reader and the symbol demangler. A
# `fn main() { return 0; }` pays for a clock it never reads.
#
# The consequence that makes this a *gate* rather than a measurement: nothing
# moves until the last edge goes. Cutting the list down without emptying it
# moves the hello-world binary by nothing at all, so a regression here is
# invisible to every size check — one re-introduced `std::fs::read` restores
# the whole floor and no test goes red. `tools/perf/std_edges.sh` counts the
# edges; this gate is what stops the count from climbing back, and the two
# read the same list from opposite ends.
#
# **Which archive.** `axle_stdlib.lib` embeds its dependencies, the runtime
# included, and it is the archive the linker loads first — so the *measured*
# floor is the stdlib's, and its own list is not yet empty. That is why
# this gate is on `axle_runtime` alone: posed on the stdlib today it would be
# red on arrival and switched off within the week, which is worse than absent.
# It moves to the stdlib when the stdlib's list falls, and `tools/perf/std_edges.sh`
# is what says whether it has.
#
# **No allowlist, deliberately.** Each forbidden module already has its seam
# inside the runtime — `ffi/os_time.rs` (clocks, sleep), `ffi/fs_shims/`
# (filesystem), `ffi/process_args/` (the command line), `concurrency/os_thread.rs`
# (threads), `concurrency/sync/sys_*.rs` (parking), `diag.rs` / `halt.rs`
# (stderr and the two early stops). A new need is one of those seams to
# extend, not an exception to grant here — an allowlist would be the door
# through which the floor comes back.
#
# The environment is **two** seams and picking the wrong one voids a proof.
# `ffi/os_env.rs` answers the runtime's own tuning knobs: names it declares
# itself, read before a second thread exists and never again, into a bounded
# stack buffer — `check_env_read_is_primed.sh` holds that precondition by
# naming its call sites, and a user-driven read routed through it would void
# the precondition rather than widen the seam. `ffi/process_env/` answers the
# *language's* environment: arbitrary names, unbounded values, read whenever
# the program says so, sound because a write is refused once a thread exists.
#
# `Duration` is the one name in these modules that costs nothing: it is
# `core`'s, pure arithmetic over two integers, naming no symbol the linker has
# to go and find. It is spelled `core::time::Duration` in the runtime for
# exactly that reason, so this gate needs no carve-out to say it.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
RUNTIME="${ROOT}/crates/4-runtime/axle_runtime/src"
GATE="check_no_std_in_runtime_leaf"

[ -d "$RUNTIME" ] || { echo "${GATE}: SKIPPED — no axle_runtime at ${RUNTIME}"; exit 0; }

# The OS-facing modules of `std`. Each is an entry point whose body reaches
# `panic!`, which is what puts the panic machinery on the link line.
FORBIDDEN='env|fs|io|net|process|thread|time'

# Both spellings: the qualified path, and the grouped `use std::{…}` that a
# path-shaped pattern reads straight past. The second is not hypothetical —
# rustfmt collapses two sibling imports into braces on its own.
hits=$(scan_production_hits "std::($FORBIDDEN)\b|use[[:space:]]+std::\{" "$RUNTIME" || true)

status=0
while IFS= read -r hit; do
    [ -n "$hit" ] || continue
    file="${hit%%:*}"
    after="${hit#*:}"
    line="${after%%:*}"
    code="${after#*:}"
    # A comment naming `std::thread::spawn` is a seam explaining what it
    # replaces, and every seam header does. The rule is about what the object
    # *names*, so the comment half of a line never counts.
    code="${code%%//*}"
    case "$code" in
        *std::*) ;;
        *) continue ;;
    esac
    grouped=0
    case "$code" in
        *"use std::{"*)
            # Only the names inside the braces decide; `use std::{ptr, mem};`
            # is core's, spelled through std, and is not an edge.
            #
            # The braces do not have to close on this line. Past the line
            # width rustfmt writes the group across several, leaving `use
            # std::{` alone and each name on its own — and those name lines
            # carry no `std::`, so the filter above drops them. Read to the
            # statement's `;` instead of to the end of the line: a
            # line-shaped rule here would pass the very form the formatter
            # produces on its own, which is how a gate ends up looking for
            # nothing.
            inner="$(sed -n "${line},\$p" "$file" | sed -e 's|//.*||' | tr '
' ' ')"
            inner="${inner#*use std::\{}"
            inner="${inner%%;*}"
            inner="${inner%%\}*}"
            if echo "$inner" | grep -qE "(^|[^a-z_])($FORBIDDEN)([^a-z_]|\$)"; then
                grouped=1
            fi
            ;;
    esac
    if [ "$grouped" -eq 0 ]; then
        echo "$code" | grep -qE "std::($FORBIDDEN)\b" || continue
    fi
    rel="${file#"$RUNTIME"/}"
    echo "${GATE}: FAIL — ${rel}:${line} names a std entry point"
    echo "    ${code}"
    status=1
done <<<"$hits"

if [ "$status" -eq 0 ]; then
    echo "${GATE}: OK (the runtime leaf names no std::{${FORBIDDEN//|/, }} entry point)"
else
    echo
    echo "One undefined std symbol in this object pulls std's codegen unit into every"
    echo "compiled program — the panic hook, the backtrace reader, the demangler — and"
    echo "no size check sees it, because the floor is all-or-nothing. Route the call"
    echo "through the seam that already covers it: ffi/os_time.rs, ffi/os_env.rs,"
    echo "ffi/fs_shims/, concurrency/os_thread.rs, concurrency/sync/sys_*.rs, diag.rs."
fi
exit "$status"
