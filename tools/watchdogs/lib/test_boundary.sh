# Shared test-region detector for the CI watchdogs.
#
# Several watchdogs scan only the *production* part of a file. What they need
# is "is this line inside test-only code?", and the answer is a set of line
# **ranges** — every `#[cfg(test)]`-attributed module with a body. Modelling it
# as a single boundary line ("everything below the first test module is test")
# is what this file used to do, and it under-scans in three separate ways, each
# of which hides real production code from every gate at once:
#
#   * a mid-file `#[cfg(test)] use …;` / `#[cfg(test)] fn helper()` trips a
#     naive marker (fixed long ago: only a *module* is a marker);
#   * `#[cfg(test)] mod tests;` — a sibling-file declaration in a module's
#     wiring header, right at the top — hid 1832 lines across 34 files
#     (`relational/graph/cfg.rs` scanned for 46 of its 334 lines,
#     `alloc_routing/mod.rs` for 16 of 300);
#   * a mid-file `#[cfg(test)] pub(crate) mod test_override { … }` test helper
#     hid the 400 production lines that followed it in
#     `axle_runtime/src/concurrency/thread/mod.rs`.
#
# The first two are read-the-marker-right bugs; the third is not fixable at all
# in the boundary model, because a test module in the middle of a file is
# legitimate and the production code resumes after it. So the model is ranges.
#
# `test_region_lines <file>` echoes one `start end` pair per test region.
# A region starts at a `#[cfg(test)]` attribute whose next non-attribute,
# non-blank line is a `mod … {` (or at a bare `mod tests {`), and ends at the
# first column-0 `}` after it — every item inside a top-level module is
# indented, so that brace is the module's own.
#
# `test_boundary_line <file>` echoes the start of the FIRST region, or 999999
# when the file has none. Kept for the callers that genuinely want "where does
# the production part stop" — a file-length count, which must not charge a file
# for its tests. A caller asking "is line N production?" wants the ranges.

WATCHDOG_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REGIONS_AWK="${WATCHDOG_LIB_DIR}/regions.awk"

# `test_region_lines <file>` echoes one `start end` pair per test region.
#
# One awk per call, which is the right cost for a caller holding one file. A
# caller holding a *list* must use `test_regions_bulk` instead — a fork per file
# dwarfs the scan itself by two orders of magnitude.
test_region_lines() {
    awk -f "$REGIONS_AWK" "$1" | while IFS=$'\t' read -r _ start end; do
        printf '%s %s\n' "$start" "$end"
    done
}

# `test_regions_bulk <file>...` echoes `file<TAB>start<TAB>end` for every test
# region in every file named, in a handful of awk processes rather than one per
# file. The chunking is `xargs`'s: ~1500 Rust paths are ~85 kB of argv, well
# past what Windows accepts in one command line, so a bare expansion would fail
# on a full tree and succeed on every fixture — green because untested at
# scale, which is the failure this suite exists to refuse.
#
# Callers read it into an awk array keyed by filename, so their own scan is one
# more pass rather than one per file.
test_regions_bulk() {
    (($# == 0)) && return 0
    printf '%s\0' "$@" | xargs -0 awk -f "$REGIONS_AWK"
}

test_boundary_line() {
    local first
    first=$(test_region_lines "$1" | head -n 1 | cut -d' ' -f1)
    printf '%s\n' "${first:-999999}"
}

# An awk prologue for a gate that scans production lines across MANY files in
# one process. Prepend it to the gate's own program:
#
#     regions=$(mktemp); test_regions_bulk "${files[@]}" >"$regions"
#     printf '%s\0' "${files[@]}" | xargs -0 awk -v regfile="$regions" \
#         "$BOUNDARY_PROLOGUE"'  … the gate rules …  '
#
# It loads the first region start per file and skips every line at or past it,
# so the gate's rules see production only — the same reading
# `test_boundary_line` gives, for one process over the whole list.
#
# Line 1 is deliberately never skipped: a gate that carries state across lines
# (brace depth, a pending chain, an open string) resets it in its own `FNR == 1`
# rule, and that rule must run even for a file whose region starts at line 1 —
# otherwise the previous file's depth leaks into this one. Line 1 of a region is
# the `#[cfg(test)]` attribute, which no gate pattern matches, so letting it
# through costs nothing.
BOUNDARY_PROLOGUE='
    BEGIN {
        while ((getline __row < regfile) > 0) {
            split(__row, __p, "\t")
            if (!(__p[1] in __stop) || __p[2] + 0 < __stop[__p[1]]) __stop[__p[1]] = __p[2] + 0
        }
        close(regfile)
    }
    FNR == 1 { __limit = (FILENAME in __stop) ? __stop[FILENAME] : 999999 }
    FNR > 1 && FNR >= __limit { next }
'
