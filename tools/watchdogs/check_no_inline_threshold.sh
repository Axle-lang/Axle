#!/usr/bin/env bash
# Forbid compiler-threshold constants outside `axle_common::limits`.
#
# Shared numeric thresholds (`STACK_ALLOC_BYTES_MAX`,
# `MEMCPY_INLINE_MAX_BYTES`, `INLINE_HINT_STMT_THRESHOLD`,
# `HUGE_PAGE_MIN_BYTES`, …) drive routing decisions both sema and
# codegen need to agree on. Defining a private local copy is a
# drift trap (CONV-007).
#
# The canonical home is `crates/0-base/axle_common/src/limits.rs`. This
# script catches any new `const FOO_THRESHOLD` / `const BAR_MAX_BYTES`
# / `const BAZ_MIN_BYTES` defined anywhere else under crates/.

set -uo pipefail

ROOT="${1:-$(pwd)}"
PATTERN='^[[:space:]]*const [A-Z_]+_(THRESHOLD|MAX_BYTES|MIN_BYTES|MAX_LEN|MIN_LEN|MAX_COUNT|MAX_DEPTH|MAX_PARAMS)\b'

found=0
while IFS= read -r line; do
    file="${line%%:*}"
    rel="${file#"$ROOT/"}"
    case "$rel" in
        # Canonical home.
        crates/0-base/axle_common/src/limits.rs) continue ;;
        # Tests / benches set their own scratch limits.
        */tests/*|*tests.rs|*/test_*.rs|crates/6-tools/axle_bench/*) continue ;;
        # Runtime is the bottom of the stack and keeps no axle_common
        # runtime dependency; its allocator threshold ships standalone.
        crates/4-runtime/axle_runtime/src/mem/memory.rs) continue ;;
        # Vendored / third-party.
        vendor/*) continue ;;
    esac
    echo "$rel: ${line#*:}"
    found=1
done < <(grep -rEn "$PATTERN" "$ROOT/crates" 2>/dev/null)

if [[ $found -ne 0 ]]; then
    echo
    echo "Move the threshold to crates/0-base/axle_common/src/limits.rs and"
    echo "import it from there. Local copies drift between sema and"
    echo "codegen — see CONV-007."
    exit 1
fi
