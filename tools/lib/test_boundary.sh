# Shared test-module boundary detector for the CI watchdogs.
#
# Several watchdogs scan only the *production* part of a file: everything
# above the inline test module. The boundary was previously the first line
# matching `#[cfg(test)]` or `mod tests`. That is wrong: a mid-file
# `#[cfg(test)] use ...;` or `#[cfg(test)] fn helper()` (both common idioms)
# trips the marker early and silently hides every production line below it
# from the scan.
#
# `test_boundary_line <file>` echoes the 1-based line number of the first
# real test-module boundary, or 999999 when the file has none. A boundary
# is only:
#   * a `#[cfg(test)]` attribute immediately followed by a `mod ...`
#     declaration — on the same line, or after intervening attribute lines
#     (e.g. `#[path = "tests.rs"]`) and blank lines, or
#   * a bare `mod tests` declaration.
# A `#[cfg(test)]` guarding anything other than a module is NOT a boundary.

test_boundary_line() {
    awk '
        { lines[NR] = $0 }
        END {
            for (i = 1; i <= NR; i++) {
                line = lines[i]
                if (line ~ /^[[:space:]]*mod[[:space:]]+tests\b/) { print i; exit }
                if (line ~ /^[[:space:]]*#\[cfg\(test\)\]/) {
                    if (line ~ /\bmod[[:space:]]/) { print i; exit }
                    j = i + 1
                    while (j <= NR && (lines[j] ~ /^[[:space:]]*#\[/ || lines[j] ~ /^[[:space:]]*$/)) j++
                    if (j <= NR && lines[j] ~ /^[[:space:]]*(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?mod[[:space:]]/) { print i; exit }
                }
            }
            print 999999
        }
    ' "$1"
}
