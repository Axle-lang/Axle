# Shared fast production-line scanner for the CI watchdogs.
#
# The line-scanning watchdogs all share one shape: walk every `*.rs` file
# under a set of crate `src/` dirs, find the lines matching a pattern that
# sit in *production* code (outside a test file and above the inline
# test-module boundary), and report them. Done naively — a `find` piped into
# a per-file `grep` plus a per-file `awk` boundary probe plus a per-hit
# `cut` — that is O(files) process forks per watchdog, ~4 forks × 800 files ×
# ~15 watchdogs. This helper collapses it:
#
#   * ONE `grep` does the whole tree walk (`--include='*.rs'`), so the
#     per-file `find`/`grep`/`basename` forks vanish.
#   * the test-module boundary (`test_boundary_line`) is computed LAZILY and
#     only for the distinct files grep actually flagged, cached across the
#     consecutive (grep groups matches by file) hits of one file. A green
#     tree flags nothing, so it forks the boundary probe zero times.
#   * line/field splitting is bash parameter expansion, not `cut`/`awk`.
#
# `scan_production_hits <ere> <dir>...` echoes one `file:line:content` per
# production hit. The caller does its own comment filtering (pipe through a
# single `grep -v`) and message formatting. Requires `test_boundary.sh` to be
# sourced first (callers already source it).

# Read `file:line:content` lines on stdin (e.g. raw `grep -rn` output) and
# echo those that are production: not a test file (`tests.rs`, `*_tests.rs`,
# anything under a `src/tests/` dir) and outside every inline test **region**
# (`test_region_lines`). The regions are probed lazily — once per distinct
# flagged file, cached across the consecutive hits `grep -r` groups per file —
# so a clean stream forks the probe zero times. Callers that need a
# non-standard grep (case-insensitive, two merged patterns, a multi-file `-l`
# pass) pipe their own `grep` output through this.
#
# Regions, not one boundary: a `#[cfg(test)] mod test_override { … }` in the
# middle of a file is legitimate and the production code resumes below it, so
# "everything after the first test module" misses that production code and no
# amount of reading the marker more carefully recovers it.
filter_production_hits() {
    local hits file after line content
    hits=$(cat)
    [[ -z "$hits" ]] && return 0

    # Every distinct flagged file, then ONE regions pass over the lot. Probing
    # per file would be the right count of *answers* and the wrong count of
    # *processes*: a pattern that flags three hundred files (`Span::dummy`, the
    # panic family) would fork three hundred times to read what one pass reads.
    local -A wanted=()
    local -a files=()
    while IFS= read -r hit; do
        file=${hit%%:*}
        case "$file" in
            */tests.rs | *_tests.rs | */src/tests/*) continue ;;
        esac
        if [[ -z "${wanted[$file]+x}" ]]; then
            wanted[$file]=1
            files+=("$file")
        fi
    done <<<"$hits"

    ((${#files[@]} == 0)) && return 0

    local -A regions=()
    local rf rs re
    while IFS=$'\t' read -r rf rs re; do
        regions[$rf]+="${rs} ${re}"$'\n'
    done < <(test_regions_bulk "${files[@]}")

    while IFS= read -r hit; do
        file=${hit%%:*}
        after=${hit#*:}
        line=${after%%:*}
        content=${after#*:}
        [[ -z "${wanted[$file]+x}" ]] && continue
        if ! line_in_regions "$line" "${regions[$file]-}"; then
            printf '%s:%s:%s\n' "$file" "$line" "$content"
        fi
    done <<<"$hits"
}

# `line_in_regions <line> <regions>` — true when <line> falls inside one of the
# `start end` pairs in <regions> (newline-separated, possibly empty).
line_in_regions() {
    local line="$1" regions="$2" start end
    [[ -z "$regions" ]] && return 1
    while read -r start end; do
        [[ -z "$start" ]] && continue
        if ((line >= start && line <= end)); then
            return 0
        fi
    done <<<"$regions"
    return 1
}

# Echo `file:line:content` for every `*.rs` production line under the given
# dirs matching the ERE <ere>. One `grep` tree walk piped through
# `filter_production_hits`. Missing dirs are skipped silently.
scan_production_hits() {
    local pattern="$1"
    shift
    grep -rnE --include='*.rs' -- "$pattern" "$@" 2>/dev/null | filter_production_hits
}

# Every workspace crate's `src/` directory, derived rather than listed.
#
# A hand-maintained target list is a gate that stops at the crate someone
# forgot to add, and says OK about the rest. The two `.unwrap()` / panic gates
# named eleven crates of twenty-five before they moved to `axle_internal_lint`: the whole
# runtime, both kernels, the stdlib and six tools were code no gate read, and
# nothing said so — a report ends in "OK", not "OK for the eleven I looked at".
# Deriving the list means a crate is covered the day it is created, which is the
# only moment anyone would have remembered to add it.
#
# The layout is `crates/<layer>/<crate>/src`, so the depth is what selects:
# `crates/axle_fuzz` sits one level up because it is outside the workspace,
# and is excluded by the same rule that includes the rest.
workspace_src_dirs() {
    local root="${1:-$(pwd)}"
    find "${root}/crates" -mindepth 3 -maxdepth 3 -name src -type d 2>/dev/null | sort
}

# `find` prune arguments for every git submodule, as declared by `.gitmodules`.
#
# A gate holds *this* repository's sources to *this* repository's rules. A
# submodule is another repository, vendored at a pinned commit: its style is
# its own, a finding there cannot be fixed from here, and the checkout it lives
# in decides whether the directory has any content at all.
#
# Both directions of that are wrong to leave in. With submodules initialised a
# developer running the documented full-suite command gets a red gate over
# source they do not own; without them the same gate scans an empty directory
# and reports OK, so it certifies a corpus it never read. Pruning by
# declaration makes the answer the same either way, and makes it honest.
#
# Echoed as a word list for `find`, so a caller splices it in:
#   find "$tree" $(submodule_prunes "$ROOT") -name '*.axle' -print
submodule_prunes() {
    local root="${1:-$(pwd)}" line path
    [[ -f "${root}/.gitmodules" ]] || return 0
    while IFS= read -r line; do
        path="${line#*= }"
        [[ -n "$path" ]] && printf -- '-path %s -prune -o ' "${root}/${path}"
    done < <(grep -E '^[[:space:]]*path[[:space:]]*=' "${root}/.gitmodules" 2>/dev/null)
}
