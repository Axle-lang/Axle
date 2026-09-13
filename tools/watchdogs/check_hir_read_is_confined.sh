#!/usr/bin/env bash
# Confine every read of the HIR — and of the tables derived from it — to
# `hir_codegen/read/`.
#
# The founding contract (CONV-001) says sema decides and codegen transcribes.
# A gate on the *shape* of a helper — say, rejecting `fn(&HirType) -> bool` —
# only catches one spelling of a violation; a lowerer that opens `cg.hir` and
# branches inline is the same drift with no signature to grep. So this gate
# targets the access itself: if a lowerer cannot reach the HIR, it cannot
# re-derive a fact from it, whatever shape it would have used.
#
# `hir_codegen/read/` is the reading surface: one function per stamped fact,
# named after the fact, returning the field or its own conservative default.
# Confining access there is what makes "which sema pass feeds this?" a single
# grep instead of a survey of every lowerer.
#
# Allowlisted, and why:
#   * `hir_codegen/read/`   — the reading surface itself; this IS the home.
#   * `hir_codegen/ctx/resolve.rs` — the addressing layer `read/` is built on.
#     `current_fn` / `type_def` answer *which node*; `read/` answers *what it
#     says*. Addressing is bounds-checked lookup, not a decision.
#   * `self.indices = ` — the line that *builds* the table, in the carrier's
#     own module. Populating is not reading, and it is exempted as that one
#     statement rather than as a whole file, so a lookup added beside it is
#     still caught.
#
# `cg.indices` IS THE HIR, PRE-INDEXED.
# `TypeIndices` is computed from the same `HirProgram` and holds the class
# member registry — `destructors`, `constructors`, `class_bases`. A lowerer
# that opens one of those maps and branches inline is doing exactly what the
# paragraph above forbids, and the maps were the half this gate did not cover.
# The bill: "what is this class's base" was asked two ways — `expr/rtti.rs`
# walked `class_bases`, `alloc/heap.rs` walked the `HirTypeDef` — and those are
# not the same map, since `class_bases` holds an entry only for a def that
# reached `TypeIndices::compute` as a `Class` / `Exception`. "Does this class
# have a destructor" was asked at five sites in three spellings, each carrying
# its own policy on an absent entry, on a question where a wrong answer frees a
# block the allocation took from a different allocator. Both are now one
# function in `read/class.rs`, and this rule is what keeps them that way.
#
# THE PATTERN COVERS THE FORMATTED SHAPE, NOT JUST THE WRITTEN ONE.
# The retired raw-builder gate reported OK over 68 real violations because it
# grepped `cg.mcg.builder.build_*` on one line and rustfmt splits a long chain
# across three. The same trap is live here: a single-line `cg.hir.` grep sees 4
# of the 14 accesses this tree carried and misses 10, written as
#
#     let f = cg
#         .hir
#         .try_function(fid)
#
# so all three shapes are matched: the inline `.hir.`, a line ending in `.hir`
# with the chain continuing below, and a continuation line opening with `.hir`.
# Comment lines are dropped — a doc comment naming the pattern it replaced is
# documentation, not an access.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

# One pattern for every shape: the `.hir` selector followed by anything that
# is not a word character, or by end of line. That covers `cg.hir.field`,
# a chain broken after `cg.hir`, a continuation line opening with `.hir`, and
# `let h = cg.hir;` — binding the program to an alias and reading through the
# alias, which enumerating shapes one by one would miss. Requiring a non-word
# character after `hir` is what keeps `hir_codegen` / `hir_builder` out.
ACCESS='\.hir([^_[:alnum:]]|$)'

# The derived-table half. Same three shapes, same reasoning: `.indices`
# followed by a non-word character or by end of line catches the inline
# `cg.indices.destructors`, a chain rustfmt broke after `cg.indices`, and an
# alias bound with `let ix = cg.indices;`.
INDICES='\.indices([^_[:alnum:]]|$)'

hits=$( { scan_production_hits "${ACCESS}" "${TARGET_DIR}"
    scan_production_hits "${INDICES}" "${TARGET_DIR}"; } |
    grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' |
    grep -vE '^[^:]+:[0-9]+:[[:space:]]*self\.indices = ' |
    grep -vE '^[^:]+/hir_codegen/read/' |
    grep -vE '^[^:]+/hir_codegen/ctx/resolve\.rs:' || true)

if [[ -n "$hits" ]]; then
    echo "HIR (or a table derived from it) read outside hir_codegen/read/:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Every fact codegen consumes was stamped by an axle_sema pass"
    echo "(CONV-001). Add a reader to hir_codegen/read/ named after the fact"
    echo "and call it from the lowerer, so the fact has exactly one reader."
    echo "A read that would have to COMPUTE something is a decision: it"
    echo "belongs in sema, stamped on the node."
    exit 1
fi

echo "OK: the HIR and its derived tables are read only through hir_codegen/read/."
