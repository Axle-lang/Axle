#!/usr/bin/env bash
# Reject a bulk memory write that does not invalidate what was cached through
# it.
#
# Codegen caches loads per block — a repeated `arr[i]` reuses the value already
# in flight rather than re-loading it. A `memset` / `memcpy` / `memmove` moves
# the contents behind every one of those, so the caches must be dropped. That
# was a *duty*: nine of the ten memory writers did not discharge it, and the one
# that did discharged it on the line below its own call, where the next writer
# would have had to notice and copy it.
#
# So the invalidation belongs to the operation. `ProgramCodegen::memset_buffer`
# / `memcpy_buffer` / `memmove_buffer` emit the write and drop the value caches,
# and this gate says they are the only way in: a raw `cg.ir().memset(` elsewhere
# is a writer that can forget, and a stale load is a wrong value with nothing
# red — the failure mode a per-block cache has by construction.
#
# The narrow invalidation is deliberate and lives in the facade: a bulk write
# changes a buffer's *contents*, not its SSA identity, so the pointer caches
# survive and a later `arr[i]` still skips reloading the slot.
#
# Exempt: `ctx/llvm_helpers.rs`, which is where the three facades call the
# kernel. That is the point of the file, not a hole in the rule.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/3-codegen/axle_codegen/src"

[[ -d "$TARGET" ]] || { echo "OK: no ${TARGET} to scan."; exit 0; }

# The three the kernel exposes, written the way rustfmt leaves them: the
# receiver and the call can end up on separate lines, so the pattern matches the
# method alone rather than a joined `cg.ir().memset(` that only one formatting
# produces.
PATTERN='\.(memset|memcpy|memmove)\('

# Prose is not a call: the idiom lowerers spell out the `@llvm.memset` they
# emit in their module docs, and a gate that reads those is a gate that cries
# wolf on the very files it exists to protect.
hits=$(scan_production_hits "$PATTERN" "$TARGET" 2>/dev/null \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*(//|/\*|\*)' \
    | grep -vE '/ctx/llvm_helpers\.rs:' \
    | grep -vE '(memset|memcpy|memmove)_buffer\(' || true)

if [[ -n "$hits" ]]; then
    echo "A bulk memory write that does not invalidate what was cached through it:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/  [FORBIDDEN] \1: /'
    echo
    echo "Emit it through ProgramCodegen::memset_buffer / memcpy_buffer /"
    echo "memmove_buffer, which drop the value caches the write invalidates."
    echo "A load cached before the write would otherwise answer from memory the"
    echo "write has already moved — a wrong value, with nothing red."
    exit 1
fi

echo "OK: every bulk memory write goes through an invalidating facade."
