# Page side of `check_sema_tree_is_current.sh` — where the generated inventory
# blocks sit in `.claude/docs/sema/tree.md`, and whether they still match.
#
# The gate owns the tree walk and the row format; this file owns the Markdown,
# so no caller parses a page and the page's shape lives in one place. The work
# itself is `sema_tree_page.awk`, beside this file.
#
# Shell and awk rather than an interpreter: a gate has to run wherever the tree
# is checked out, and it runs in an image built from `debian:12-slim` with no
# Python installed. A missing interpreter does not read as a missing
# interpreter — `if ! drift=$(…)` cannot tell it from a page that has drifted,
# so the gate reports an inventory that disagrees with a tree that was never
# read. That is the one failure a gate must not have.
#
# `sema_tree_page_check <page> <block>…` echoes the rows that disagree and
# returns 1 when there are any.
#
# `sema_tree_page_write <page> <block>…` replaces each block's body in place,
# and leaves the page untouched on failure — a half-rewritten inventory is
# worse than the stale one it replaced, because it reads as generated.

: "${WATCHDOG_LIB_DIR:=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)}"

SEMA_TREE_PAGE_AWK="${WATCHDOG_LIB_DIR}/sema_tree_page.awk"

# `sema_tree_page_run <mode> <page> <block>…`
sema_tree_page_run() {
  local mode="$1" page="$2"
  shift 2
  awk -v mode="$mode" -v page="$page" -v blocks="$*" -f "$SEMA_TREE_PAGE_AWK"
}

sema_tree_page_check() {
  sema_tree_page_run check "$@"
}

sema_tree_page_write() {
  local page="$1" out
  out=$(mktemp)
  if ! sema_tree_page_run write "$@" >"$out"; then
    rm -f "$out"
    return 1
  fi
  mv "$out" "$page"
}
