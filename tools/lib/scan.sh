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
# anything under a `src/tests/` dir) and before the file's inline test-module
# boundary. The boundary is probed lazily — once per distinct flagged file,
# cached across the consecutive hits `grep -r` groups per file — so a clean
# stream forks the probe zero times. Callers that need a non-standard grep
# (case-insensitive, two merged patterns, a multi-file `-l` pass) pipe their
# own `grep` output through this.
filter_production_hits() {
    local last_file="" last_boundary=0 file after line content
    while IFS= read -r hit; do
        file=${hit%%:*}
        after=${hit#*:}
        line=${after%%:*}
        content=${after#*:}
        case "$file" in
            */tests.rs | *_tests.rs | */src/tests/*) continue ;;
        esac
        if [[ "$file" != "$last_file" ]]; then
            last_boundary=$(test_boundary_line "$file")
            last_file=$file
        fi
        if ((line < last_boundary)); then
            printf '%s:%s:%s\n' "$file" "$line" "$content"
        fi
    done
}

# Echo `file:line:content` for every `*.rs` production line under the given
# dirs matching the ERE <ere>. One `grep` tree walk piped through
# `filter_production_hits`. Missing dirs are skipped silently.
scan_production_hits() {
    local pattern="$1"
    shift
    grep -rnE --include='*.rs' -- "$pattern" "$@" 2>/dev/null | filter_production_hits
}
