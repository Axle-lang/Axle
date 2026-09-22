#!/usr/bin/env bash
# check_sema_tree_is_current.sh
#
# Tripwire: the module inventory in `.claude/docs/sema/tree.md` describes the
# tree as it is now.
#
# The page answers "where is this decided" and "how many decisions are there"
# by lookup instead of by a tree walk, and both answers are only worth having
# if they are current. Hand-maintained, they were not: 320 of its 376 file
# rows disagreed with the tree, one crate's rows had been overwritten with
# another's counts, and a file that had become a directory was still listed as
# a file. None of that is visible to a reader — a stale inventory reads exactly
# like a fresh one, which is why it needs a gate rather than a convention.
#
# ## The metric, stated rather than inferred
#
# A file's number is its **production lines**: total lines minus every
# `#[cfg(test)]` region, read through this suite's own `test_region_lines` —
# the same reading `axle_internal_lint`'s `file-too-long` counts, so a row here
# and that cap answer about one thing.
#
# A file the parent module declares under `#[cfg(test)] mod <name>;` is whole
# cloth test code even though nothing inside it is marked: the boundary scanner
# sees only production there. Such a file carries a `[test]` tag and its raw
# line count, so its lines are visible without being counted as production.
#
# A directory's number is the sum over every `.rs` beneath it, and its file
# count is how many there are.
#
# ## The layout, likewise
#
# Files first in name order, then subdirectories in name order, each row's
# number right-aligned at `NUM_COL`. Chosen here rather than recovered from the
# page: a generated block has no history to honour, and a layout nobody states
# is one the next writer has to guess.
#
# `--write` regenerates the blocks in place; with no flag the gate reports the
# rows that disagree and fails.
set -euo pipefail

ROOT="${1:-$(pwd)}"
MODE="${2:-check}"
if [ "${1:-}" = "--write" ]; then
  ROOT="$(pwd)"
  MODE="--write"
fi

PAGE="${ROOT}/.claude/docs/sema/tree.md"
# Each fenced block of the page, in the order they appear, with the crate whose
# `src/` it inventories. A block is found by its opening `src/` line.
CRATES=(
  "crates/2-sema/axle_sema/src"
  "crates/2-sema/axle_hir_facts/src"
)
NUM_COL=48

# shellcheck source=lib/test_boundary.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/test_boundary.sh"
# shellcheck source=lib/sema_tree_page.sh
source "${WATCHDOG_LIB_DIR}/sema_tree_page.sh"

# `production_lines <file>` — total minus every test region.
production_lines() {
  local f="$1" total skipped=0 s e
  total=$(wc -l <"$f")
  while read -r s e; do
    [ -z "$s" ] && continue
    skipped=$((skipped + e - s + 1))
  done < <(test_region_lines "$f")
  printf '%s\n' "$((total - skipped))"
}

# `is_test_module <dir> <stem>` — does the parent declare it `#[cfg(test)] mod`?
# The parent is `<dir>/mod.rs` or the sibling `<dir>.rs`; both spellings exist
# in this tree and a file reached through either is the same kind of file.
is_test_module() {
  local dir="$1" stem="$2" parent
  for parent in "${dir}/mod.rs" "${dir}.rs"; do
    [ -f "$parent" ] || continue
    if grep -qE "^[[:space:]]*#\[cfg\(test\)\][[:space:]]*$" "$parent" \
      && grep -A2 -E "^[[:space:]]*#\[cfg\(test\)\][[:space:]]*$" "$parent" \
      | grep -qE "^[[:space:]]*(pub[^ ]* )?mod[[:space:]]+${stem}[[:space:]]*;"; then
      return 0
    fi
  done
  return 1
}

# `row <indent> <label> <number> [suffix]` — one line, number right-aligned.
row() {
  local indent="$1" label="$2" num="$3" suffix="${4:-}" pad
  pad=$((NUM_COL - ${#indent} - ${#label} - ${#num}))
  [ "$pad" -lt 1 ] && pad=1
  printf '%s%s%*s%s%s\n' "$indent" "$label" "$pad" "" "$num" "$suffix"
}

# `walk <dir> <indent>` — the rows under `dir`, and its own total on stdout's
# last line as `TOTAL <lines> <files>` for the caller to fold in.
walk() {
  local dir="$1" indent="$2" total=0 files=0 f stem n sub out
  local -a plain=() subdirs=()
  while IFS= read -r f; do plain+=("$f"); done < <(
    find "$dir" -maxdepth 1 -name '*.rs' -printf '%f\n' 2>/dev/null | LC_ALL=C sort
  )
  while IFS= read -r f; do
    [ -n "$f" ] && subdirs+=("$f")
  done < <(find "$dir" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' 2>/dev/null | LC_ALL=C sort)

  for stem in "${plain[@]}"; do
    if is_test_module "$dir" "${stem%.rs}"; then
      n=$(wc -l <"${dir}/${stem}")
      row "$indent" "$stem" "$n" "  [test]"
    else
      n=$(production_lines "${dir}/${stem}")
      row "$indent" "$stem" "$n"
      total=$((total + n))
    fi
    files=$((files + 1))
  done

  for sub in "${subdirs[@]}"; do
    out=$(walk "${dir}/${sub}" "${indent}  ")
    local last
    last=$(printf '%s\n' "$out" | tail -n 1)
    row "$indent" "${sub}/" "$(echo "$last" | cut -d' ' -f2)" \
      "  ($(echo "$last" | cut -d' ' -f3) fichiers)"
    printf '%s\n' "$out" | sed '$d'
    total=$((total + $(echo "$last" | cut -d' ' -f2)))
    files=$((files + $(echo "$last" | cut -d' ' -f3)))
  done
  printf 'TOTAL %s %s\n' "$total" "$files"
}

# The block for one crate: `src/` and everything under it.
block_for() {
  local dir="$1" out
  out=$(walk "$dir" "  ")
  printf 'src/\n'
  printf '%s\n' "$out" | sed '$d'
}

# Each block is generated into its own file: a NUL-joined string does not
# survive command substitution, and handing the page and the blocks to one
# process on stdin is a fight the block text wins — it is read as the program.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
generated=()
for c in "${CRATES[@]}"; do
  block_for "${ROOT}/${c}" >"${tmp}/$(printf '%s' "$c" | tr '/' '_')"
  generated+=("${tmp}/$(printf '%s' "$c" | tr '/' '_')")
done

if [ "$MODE" = "--write" ]; then
  sema_tree_page_write "$PAGE" "${generated[@]}"
  echo "rewrote ${#generated[@]} block(s) in $PAGE"
  exit 0
fi

if ! drift=$(sema_tree_page_check "$PAGE" "${generated[@]}"); then
  echo "$drift" >&2
  echo "FAIL: .claude/docs/sema/tree.md no longer describes the tree it inventories." >&2
  echo "      Regenerate it: bash tools/watchdogs/check_sema_tree_is_current.sh --write" >&2
  exit 1
fi
echo "OK: the sema module inventory matches the tree."
