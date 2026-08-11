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
#     (`relational/cfg.rs` scanned for 46 of its 334 lines,
#     `alloc_routing/mod.rs` for 16 of 300);
#   * a mid-file `#[cfg(test)] pub(crate) mod test_override { … }` test helper
#     hid the 400 production lines that followed it in
#     `axle_runtime/src/concurrency/thread.rs`.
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

test_region_lines() {
    awk '
        # A `mod …` declaration opens a body when its line carries the `{`.
        # A `mod x;` names a sibling file and leaves this one going.
        function opens_body(s) { return s ~ /\{/ }
        # Unescaped `"` on a line, ignoring a `//` comment that starts outside a
        # string. Used to track a plain multi-line literal.
        function quote_parity(s,   i, c, prev, n, instr2) {
            n = 0
            prev = ""
            for (i = 1; i <= length(s); i++) {
                c = substr(s, i, 1)
                if (!instr2 && c == "/" && prev == "/") break
                if (c == "\"" && prev != "\\") { n++; instr2 = !instr2 }
                prev = (prev == "\\" && c == "\\") ? "" : c
            }
            return n % 2
        }
        {
            lines[NR] = $0
            # Mark the lines that sit inside a multi-line string literal. A test
            # module routinely embeds Axle source, whose own column-0 `}` would
            # otherwise close the region early and expose the rest of the module
            # as production — which is how `size_effect/mod.rs` reported a
            # test-only `panic!` as a CONV-023 violation and how `hover.rs`
            # reported its Axle fixtures as top-level items. Two carriers: a raw
            # string (`r#"` … `"#`) and a plain `"` literal spanning lines.
            instr[NR] = inraw || inplain
            if (inraw) {
                if ($0 ~ /"#/) inraw = 0
            } else if ($0 ~ /r#"/ && $0 !~ /"#/) {
                inraw = 1
            } else if (quote_parity($0)) {
                inplain = !inplain
            }
        }
        END {
            for (i = 1; i <= NR; i++) {
                line = lines[i]
                start = 0
                if (line ~ /^[[:space:]]*mod[[:space:]]+tests[[:space:]]*\{/) {
                    start = i
                } else if (line ~ /^[[:space:]]*#\[cfg\(test\)\]/) {
                    if (line ~ /[[:space:]]mod[[:space:]]/) {
                        if (opens_body(line)) start = i
                    } else {
                        j = i + 1
                        while (j <= NR && (lines[j] ~ /^[[:space:]]*#\[/ || lines[j] ~ /^[[:space:]]*$/)) j++
                        if (j <= NR && lines[j] ~ /^[[:space:]]*(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?mod[[:space:]]/ && opens_body(lines[j])) start = i
                    }
                }
                if (start == 0) continue
                # Close at the first column-0 "}" — a nested item is indented.
                end = NR
                for (k = start + 1; k <= NR; k++) {
                    if (!instr[k] && lines[k] ~ /^\}/) { end = k; break }
                }
                print start, end
                i = end
            }
        }
    ' "$1"
}

test_boundary_line() {
    local first
    first=$(test_region_lines "$1" | head -n 1 | cut -d' ' -f1)
    printf '%s\n' "${first:-999999}"
}
