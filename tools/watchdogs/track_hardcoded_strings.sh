#!/usr/bin/env bash
# Track hardcoded string literals across the project. Read-only —
# never fails the build. Prints a global count + top-N file
# leaderboard so future commits that introduce string-literal
# proliferation show up at review time, without flagging the files
# whose explicit JOB is to hold string constants.
#
# Allow-list (skipped entirely): files designed to centralise
# strings — LLVM labels (`labels/`), error / diagnostic messages
# (`error/msg/`), ABI symbol & path constants (`axle_common::abi`),
# the runtime's FFI-string surface (`marshal.rs`, `ffi.rs`,
# `exception.rs`), HIR naming helpers, stdlib-metadata schema
# definitions, the LSP surface (full of protocol field names), and
# the CLI entry-point (clap option literals).
#
# Also skipped: every `tests/` integration directory, every
# `#[cfg(test)]` / `mod tests` block inside a production file
# (counting stops at the first such line), and every `build.rs`
# build script (one-shot cargo: directives + diagnostic strings).
#
# Doc-comments (`///`, `//!`) and bare line comments are excluded
# by the awk filter — the script only counts lines whose code path
# contains a `"..."` literal.
#
# Usage:
#   bash tools/watchdogs/track_hardcoded_strings.sh           # repo root summary
#   bash tools/watchdogs/track_hardcoded_strings.sh -v        # + full per-line listing of top file
#   bash tools/watchdogs/track_hardcoded_strings.sh <root>    # explicit repo root
#
# This is a TRACKING script, not a CI gate. Exits 0 always.

set -euo pipefail

VERBOSE=0
ROOT=""
for arg in "$@"; do
    case "$arg" in
        -v|--verbose) VERBOSE=1 ;;
        *) ROOT="$arg" ;;
    esac
done
ROOT="${ROOT:-$(pwd)}"

# Files / path fragments allowed to hold string literals without
# counting. Anything whose path contains one of these substrings is
# skipped entirely. Add new entries here when a new module's
# legitimate role is "centralise strings".
ALLOW_PATTERNS=(
    # LLVM label factory — every emitted label string flows through here.
    'crates/3-codegen/axle_codegen_lowering/src/labels/'

    # Codegen diagnostic messages.
    'crates/3-codegen/axle_codegen_lowering/src/error/msg/'
    'crates/3-codegen/axle_codegen_lowering/src/error/mod.rs'

    # Sema diagnostic messages + the named error-factory module.
    'crates/2-sema/axle_sema_core/src/error/'

    # Parse / lex diagnostics.
    'crates/1-frontend/axle_parser/src/error.rs'
    'crates/1-frontend/axle_lexer/src/error.rs'

    # Diagnostic infra (error codes + rendering).
    'crates/0-base/axle_diagnostics/src/'

    # ABI symbol / function / module / printf-spec / runtime-symbol
    # constants — the single source of truth for every FFI string.
    'crates/0-base/axle_common/src/abi/'

    # HIR naming helpers — exception class names, internal prefixes,
    # ctor / dtor suffixes.
    'crates/0-base/axle_hir_core/src/naming.rs'

    # The handle-method half of the same module — compiler-recognised
    # method names, the same centralising role.
    'crates/0-base/axle_hir_core/src/naming/'

    # Stdlib metadata schema — class / function / trait export
    # records that include string fields by definition.
    'crates/0-base/axle_hir_exports/src/'

    # Runtime FFI surface — `extern "C"`, panic strings,
    # `AxleString` marshal helpers.
    'crates/4-runtime/axle_runtime/src/ffi/'
    'crates/4-runtime/axle_runtime/src/exception/'

    # LSP — Language-Server-Protocol field names + capability
    # advertisements. Protocol-mandated string content.
    'crates/6-tools/axle_lsp/src/'

    # CLI — clap option strings, help text, output formatting.
    'crates/6-tools/axle_cli/src/main.rs'
    'crates/6-tools/axle_cli/src/commands/'

    # Bench harness — table headers, csv columns.
    'crates/6-tools/axle_bench/src/'

    # Build scripts (one per crate).
    'build.rs'
    'build_modules/'

    # Integration tests.
    '/tests/'
    'crates/5-stdlib/axle_stdlib_macros/'

    # Token spellings & keyword surface — the lexer's job is to map
    # source bytes to token kinds, so the file is a string table.
    'crates/1-frontend/axle_lexer/src/token.rs'
    'crates/1-frontend/axle_lexer/src/lib.rs'
    'crates/1-frontend/axle_lexer/src/keywords.rs'

    # Pretty-printers (HIR dump, AST dump, sema diagnostics output).
    # Each method emits a string fragment per node shape.
    '/pretty/'
    '/pretty.rs'

    # Doc generator — produces HTML / markdown, every site is a
    # template literal.
    'crates/7-dev/axle_doc/'

    # Native stdlib shims — env-var names, path separators,
    # printf format strings, libc-side text.
    'crates/5-stdlib/axle_stdlib/native/'

    # Linker / object emit — `lld` / `link.exe` flag spellings.
    'crates/3-codegen/axle_codegen/src/binary/'

    # AST type names — `IntLiteral`, `Class`, `Method`, …
    'crates/0-base/axle_ast/src/types.rs'

    # Parser messages module — diagnostic templates.
    'crates/1-frontend/axle_parser/src/messages.rs'

    # Codegen attribute names (`@inline`, `@noinline`, …).
    'crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/names.rs'

    # Primitive-receiver method-name dispatch table. LHS spellings
    # (`"length"`, `"byteAt"`, …) are the AST-level method-name
    # vocabulary — the parser hands them in as borrowed `&str` and
    # sema matches against the same literal here. Same model as
    # the lexer's token table : these are language keywords, not
    # contracts between modules. RHS FFI symbols already live in
    # `axle_common::abi::stdlib_text`.
    'crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/intrinsics/primitives.rs'

    # LLVM metadata labels (TBAA leaves + future `range` / `fpmath`
    # / scoped-noalias node names). Single-file authoritative ;
    # not duplicated elsewhere in the codebase.
    'crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/'

    # Runtime native code carrying `extern "C"`, `#[cfg(target_os
    # = "linux")]`, panic-message format strings, and libc-side
    # text. Legitimate Rust attribute + diagnostic surface, not a
    # cross-module contract.
    'crates/4-runtime/axle_runtime/src/mem/heap/memory.rs'
    'crates/4-runtime/axle_runtime/src/mem/shared/refcount.rs'
    'crates/4-runtime/axle_runtime/src/mem/arena/'
    'crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs'
    'crates/4-runtime/axle_runtime/src/concurrency/sync/primitives/mutex.rs'
    'crates/4-runtime/axle_runtime/src/concurrency/thread/mod.rs'

    # Target-triple constants (canonical home — every consumer
    # imports `TARGET_TRIPLE_*` from here) + `cfg!(target_os =
    # "linux")` host-detection (Rust attribute idiom).
    'crates/0-base/axle_common/src/target/identity.rs'
    'crates/0-base/axle_common/src/target/mod.rs'

    # HIR invariant-violation diagnostics — every line is a
    # one-shot `panic!`/`debug_assert!` format string explaining
    # an internal-consistency check (no two `panic!`s share a
    # template).
    'crates/0-base/axle_hir/src/integrity/invariants.rs'

    # Sema's IdTable freeze diagnostics — `assert_unfrozen` format
    # context per call site. Same shape as invariants.rs.
    'crates/2-sema/axle_sema_lowering/src/hir_builder/tables/names.rs'

    # LLVM-attribute API thin wrappers — `debug_assert` messages
    # naming the attribute that failed to resolve.

    # `tests.rs` files — top-level test modules inside src/.
    'tests.rs'
    '_tests.rs'
)

is_allowed() {
    local f="$1"
    for pat in "${ALLOW_PATTERNS[@]}"; do
        if [[ "$f" == *"$pat"* ]]; then return 0; fi
    done
    return 1
}

HITS_FILE=$(mktemp)
TOP_FILE=""
trap 'rm -f "$HITS_FILE"' EXIT

TOTAL=0
FILE_COUNT=0

# Collect the non-allowlisted files first (the allow-list check is a bash
# builtin — no fork per file).
scan_files=()
while IFS= read -r -d '' file; do
    is_allowed "$file" || scan_files+=("$file")
done < <(find "$ROOT/crates" -name '*.rs' -type f -print0)

# One awk pass over every non-allowlisted file replaces the per-file
# `grep|head|cut` boundary probe plus per-file counting awk (~4 forks ×
# hundreds of files). Per file: count code lines (not pure `//` comments)
# bearing a `"..."` literal, stopping at the first `#[cfg(test)]` / `mod
# tests` line (the looser boundary this tracker has always used — NOT the
# stricter `test_boundary.sh` mod-guarded one). Emits `<count> <path>` when
# count > 0; state resets on each new file (`FILENAME` change).
if (( ${#scan_files[@]} > 0 )); then
    printf '%s\0' "${scan_files[@]}" | xargs -0 awk '
        function flush() { if (cur != "" && c > 0) printf "%6d %s\n", c, cur }
        FILENAME != cur { flush(); cur = FILENAME; c = 0; stop = 0 }
        stop { next }
        /^[[:space:]]*#\[cfg\(test\)\]/ { stop = 1; next }
        /^[[:space:]]*mod tests([^A-Za-z0-9_]|$)/ { stop = 1; next }
        /^[[:space:]]*\/\// { next }
        /"[^"]*"/ { c++ }
        END { flush() }
    ' > "$HITS_FILE"
fi

if [[ -s "$HITS_FILE" ]]; then
    while read -r count _; do
        TOTAL=$((TOTAL + count))
        FILE_COUNT=$((FILE_COUNT + 1))
    done < "$HITS_FILE"
fi

echo "Hardcoded string-literal lines outside the allow-list:"
echo "  total lines : $TOTAL"
echo "  files       : $FILE_COUNT"
echo
echo "Top 25 offenders:"
sort -rn "$HITS_FILE" | head -25 | while read -r count path; do
    rel="${path#$ROOT/}"
    printf "  %5d  %s\n" "$count" "$rel"
done

# Stash the worst-offender path for the -v listing below.
TOP_FILE=$(sort -rn "$HITS_FILE" | head -1 | awk '{ print $2 }')

if (( VERBOSE == 1 )) && [[ -n "$TOP_FILE" ]]; then
    echo
    echo "── Verbose: per-line dump of $(basename "$TOP_FILE") ──"
    test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]|^[[:space:]]*mod tests\b' "$TOP_FILE" 2>/dev/null | head -1 | cut -d: -f1 || true)
    [[ -z "$test_start" ]] && test_start=999999
    awk -v lim="$test_start" '
        NR >= lim { exit }
        /^[[:space:]]*\/\// { next }
        /"[^"]*"/ { printf "  L%d: %s\n", NR, $0 }
    ' "$TOP_FILE"
fi

echo
echo "(This is a tracking script, not a CI gate. Move newly-justified"
echo " string-bearing files into ALLOW_PATTERNS in $0 when a centralised"
echo " role lands.)"
