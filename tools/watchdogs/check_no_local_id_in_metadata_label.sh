#!/usr/bin/env bash
# An LLVM metadata node label is built from a NAME, never from an id.
#
# A `TypeId` / `FunctionId` / `LocalId` is minted in registration order
# *within one compilation*. LLVM metadata outlives that: the stdlib
# compiles each `.axle` module to its own bitcode blob and the blobs are
# merged, and LLVM unifies TBAA type nodes **by name**. A label spelled
# `axle_struct.{TypeId}` therefore named one class in one module and a
# different class in another; after the merge the two nodes became one,
# and every optimisation above `-O1` was told that two unrelated field
# accesses had the same type. What that produced was a field read
# answering with another object's bytes — no diagnostic, nothing for
# `module.verify()` to catch, and a corrupted heap several allocations
# later.
#
# The gate is on the signature, because the signature is what makes the
# mistake unwritable: a factory that takes `&str` cannot be handed an id.
#
# Two rules:
#   1. Every metadata-node label factory (`ll_*_node`) takes a `&str`, not
#      an integer.
#   2. `TBAA_STRUCT_PREFIX` is spelled in `labels.rs` alone, so no second
#      producer can mint a label the factory never saw.
#
# Rule 1 reads JOINED signatures (`lib/signatures.sh`) and not raw lines:
# rustfmt breaks a signature past its width, and a factory that grew a
# second parameter would split across three lines and stop matching a
# one-line pattern. Rule 2 scans every crate rather than only the codegen
# one — the prefix is a `axle_common` constant, so any crate can name it,
# and a second producer in the codegen *kernel* would be just as fatal.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/signatures.sh
source "${SCRIPT_DIR}/lib/signatures.sh"

ROOT="${1:-$(pwd)}"
LABELS="${ROOT}/crates/3-codegen/axle_codegen/src/labels.rs"

if [[ ! -f "$LABELS" ]]; then
    echo "OK: no labels.rs under ${ROOT} to scan."
    exit 0
fi

status=0

# 1. Signature of every metadata-node label factory.
numeric=$(signature_stream "$LABELS" \
    | grep -E 'fn ll_[a-z0-9_]*node\(' \
    | grep -E ':[[:space:]]*(u8|u16|u32|u64|usize|i8|i16|i32|i64|isize)\b' || true)
if [[ -n "$numeric" ]]; then
    echo "A metadata-node label factory takes a numeric id:"
    printf '%s\n' "$numeric" | sed -E "s|^${ROOT}/||" | sed -E 's/^/[FORBIDDEN] /'
    echo
    echo "Take the type's declared name (\`&str\`). An id is minted per"
    echo "compilation and this label outlives one: the stdlib's per-module"
    echo "blobs are merged, and LLVM unifies TBAA nodes by name."
    status=1
fi

# 2. One producer for the prefix. The constant's own definition is not a
#    producer — it is what the producer reads.
strays=$(grep -rn 'TBAA_STRUCT_PREFIX' "${ROOT}/crates" \
    --include='*.rs' 2>/dev/null \
    | grep -v '/labels\.rs:' \
    | grep -v '/abi/llvm_md\.rs:' \
    | grep -vE ':[0-9]+:[[:space:]]*(//|///|//!)' || true)
if [[ -n "$strays" ]]; then
    echo "TBAA_STRUCT_PREFIX is spelled outside labels.rs:"
    printf '%s\n' "$strays" | sed -E "s|^${ROOT}/||" | sed -E 's/^/[FORBIDDEN] /'
    echo
    echo "Route the label through \`labels::ll_tbaa_struct_node\` so one"
    echo "function decides what a TBAA type node is called."
    status=1
fi

if [[ $status -ne 0 ]]; then
    exit 1
fi

echo "OK: metadata node labels are built from names, and one factory builds them."
