#!/usr/bin/env bash
# Reject the panic family (`panic!` / `unreachable!` / `todo!` /
# `unimplemented!`) and empty `.expect("")` in compiler production code.
#
# A panic-family macro is a crash with no user-facing diagnostic — the
# unwind can even cross the FFI boundary. A case that "cannot happen" is
# modelled as a propagated internal error (`internal_err(msg::…)` in
# codegen, `SemanticError::*` in sema) or, when genuinely unreachable, as
# `.expect("<invariant>")` whose message IS the invariant. An empty
# `.expect("")` documents nothing and is treated as a violation.
#
# Tolerated locations:
#   * `tests/` directories and `tests.rs` / `*_tests.rs` files.
#   * `src/tests/` subdirectories.
#   * lines inside an inline test module (see tools/lib/test_boundary.sh).
#   * comment lines (doc strings naming the macros as anti-patterns).
#   * the CONST_CONTEXT allowlist below — a panic in a `const` initialiser is
#     evaluated by the compiler, so it is a build failure and not a crash.
#     That is the only shape CONV-023's rationale does not reach.
#
# The audited tree is every workspace crate's `src/`, derived by
# `workspace_src_dirs` rather than listed here — see its header for why a
# hand-maintained list is a gate that stops where someone's memory did.
#
# See CONV-022 / CONV-023. Same shape as tools/check_no_unwrap.sh.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
mapfile -t TARGETS < <(workspace_src_dirs "${ROOT}")

# A panic the compiler evaluates, not one a program reaches.
#
# One entry per silenced site, `<repo-relative path>|<substring of the line>`,
# and the substring is what keeps the exemption from spreading: it names the
# single macro call that was justified, so a second panic added to the same
# file is still reported. An entry matching nothing fails the run — a stale
# exemption is a hole waiting for the next edit to fall into, and the whole
# point of writing them down is that they are re-read.
CONST_CONTEXT=(
    # `CHUNK_LAYOUT` is a `const`: `CHUNK_SIZE` and `ALIGN` are local
    # constants, so an edit making the arena chunk layout invalid fails to
    # compile. Modelling it as a typed error would move a build failure to
    # runtime, which is the wrong direction.
    "crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs|arena chunk layout is statically invalid"
)

# Panic-family macro invocations plus empty `.expect("")`.
hits=$(scan_production_hits '\b(panic|unreachable|todo|unimplemented)!|\.expect\(""\)' "${TARGETS[@]}" | grep -vE ':[0-9]+:[[:space:]]*//' || true)

for entry in "${CONST_CONTEXT[@]}"; do
    path="${entry%%|*}"
    text="${entry#*|}"
    # An entry whose file is not in this tree is not applicable — the gate is
    # run against fixture roots holding one crate, and an inapplicable entry
    # is not a stale one.
    [[ -f "${ROOT}/${path}" ]] || continue
    if ! printf '%s\n' "$hits" | grep -F "$path" | grep -qF "$text"; then
        echo "check_no_panic_family: stale CONST_CONTEXT entry — nothing matches"
        echo "  ${entry}"
        echo
        echo "The site it exempts is gone or reworded. Delete the entry: an"
        echo "exemption nobody needs silences the next violation that lands there."
        exit 1
    fi
    hits=$(printf '%s\n' "$hits" | grep -vF "$text" || true)
done

if [[ -n "$hits" ]]; then
    echo "panic-family macro / empty .expect(\"\") found in production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Replace with one of:"
    echo "  * 'internal_err(msg::…)' (codegen) / 'SemanticError::*' (sema),"
    echo "    propagated as data — the case becomes a diagnostic, not a crash."
    echo "  * '.expect(\"<invariant reason>\")' when genuinely unreachable."
    echo
    echo "See CONV-022 / CONV-023."
    exit 1
fi

echo "OK: no panic-family macros in production code across the workspace crates."
