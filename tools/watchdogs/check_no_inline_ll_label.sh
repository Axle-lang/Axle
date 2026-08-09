#!/usr/bin/env bash
# Reject inline LLVM label spellings in codegen — both the
# `format!("some.llvm.label.{}", …)` shape and a bare `"some.label"`
# string literal handed straight to a builder call.
#
# Every LLVM label / global / intrinsic name handed to inkwell goes
# through a typed factory or constant: `axle_codegen::labels`
# (`LL_*`, `ll_load_local`, `ll_field_gep`, `ll_string_global`,
# `ll_fma_intrinsic`, …) on the codegen side, and a file-local `const`
# on the kernel side, which is language-agnostic (R-09) and therefore
# cannot reach `labels.rs`. Either way the spelling is named once and
# the call site passes the name, never the literal.
#
# Two scan roots, because a label minted in the kernel is just as
# inline as one minted in codegen:
#   * crates/3-codegen/axle_codegen/src        (exempt: labels.rs — the table)
#   * crates/3-codegen/axle_codegen_kernel/src (file-local `const` is the form)
#
# The bare-literal half only fires in *argument position* (the literal
# is preceded by `(` or `,`): that is what distinguishes a label handed
# to a builder from a named `const NAME: &str = "…";` declaration —
# which is the very form this gate asks for — and from a data literal
# that merely happens to be dotted (`"ld.lld"`, `"module.obj"`). The
# label shape itself is narrow (dot-separated lowercase, or a `.str` /
# `llvm.` / `__axle…` prefix) so diagnostic and invariant strings, which
# carry spaces and capitals, never match. `""` — inkwell's unnamed-value
# idiom — carries no shape and never matches.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIRS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/3-codegen/axle_codegen_kernel/src"
)
LABELS_FILE="${ROOT}/crates/3-codegen/axle_codegen/src/labels.rs"

# A label fragment: `.str…`, `llvm.…`, `__axle….…`, or a dot-separated
# lowercase chain (`arena.fast.ptr`).
LABEL_SHAPE='\.str[a-z0-9_.]*|llvm\.[a-z0-9_.]+|__axle[a-z0-9_]*\.[a-z0-9_.]+|[a-z][a-z0-9_]*(\.[a-z0-9_]+)+'
# Shape 1: a format!-built label (`format!("arena.fast.{}", n)`).
PAT_FORMAT='format!\("(\.str|llvm\.|__axle|[a-z]+\.[a-z._]+)\.\{'
# Shape 2: a complete label literal in argument position.
PAT_LITERAL="[(,][[:space:]]*\"(${LABEL_SHAPE})\""

hits=$(scan_production_hits "${PAT_FORMAT}|${PAT_LITERAL}" "${TARGET_DIRS[@]}" \
    | grep -vF "${LABELS_FILE}:" \
    | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo "Inline LLVM-label spellings found in codegen:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Name the label once and pass the name:"
    echo "  * axle_codegen  -> a \`LL_*\` const or \`ll_*(…)\` factory in"
    echo "    crates/3-codegen/axle_codegen/src/labels.rs"
    echo "  * axle_codegen_kernel -> a file-local \`const NAME: &str = …\`"
    echo "    (the kernel is language-agnostic and cannot reach labels.rs)"
    echo "Inline label spellings bypass the central vocabulary and are"
    echo "rejected by CI."
    exit 1
fi

echo "OK: no inline LLVM-label spellings under ${TARGET_DIRS[*]}."
