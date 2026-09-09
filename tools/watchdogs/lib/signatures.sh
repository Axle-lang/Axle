#!/usr/bin/env bash
# Rust `fn` signatures, each joined onto ONE line, for the gates that read
# a signature rather than a body.
#
# Why this exists: rustfmt breaks a signature past its width across several
# lines, so a gate whose pattern assumes `fn name(args) -> T` on one line is
# looking for a shape the formatter is free not to produce. That is not a
# hypothetical — a gate this suite has since retired reported OK over a tree full of
# real violations because its pattern assumed one line and rustfmt had split
# the chain across three. A signature gate must be written against the shape
# the formatter emits, and the way to be independent of where it chose to
# break is to put the pieces back together first.
#
# Output: `path:firstline:<signature joined by single spaces>`, one per `fn`.
# The line number is the `fn` keyword's own line, so a report points where a
# reader expects.

# signature_stream <root-dir> [find-name-glob]
#
# Walks `$1` for `*.rs` (or `$2`) and emits the joined signature of every
# `fn`. A signature runs from the `fn` keyword to the point its parameter
# list closes and the item's `{`, `;` or `where` follows.
signature_stream() {
    local root="$1"
    local glob="${2:-*.rs}"
    [[ -d "$root" || -f "$root" ]] || return 0
    find "$root" -name "$glob" -type f -print0 2>/dev/null \
        | xargs -0 awk '
        function emit() {
            if (buf != "") {
                gsub(/[[:space:]]+/, " ", buf)
                print FILENAME ":" start ":" buf
            }
            buf = ""
        }
        function scan(text,   i, c, instr, esc) {
            # Parens outside a string literal. A signature may carry a `"` in
            # a `#[link_name = "..."]`-shaped default, and a `(` inside one is
            # not structure.
            instr = 0; esc = 0
            for (i = 1; i <= length(text); i++) {
                c = substr(text, i, 1)
                if (esc) { esc = 0; continue }
                if (c == "\\") { esc = 1; continue }
                if (c == "\"") { instr = !instr; continue }
                if (instr) continue
                if (c == "(") { depth++; seen_open = 1 }
                else if (c == ")") depth--
            }
        }
        {
            if (buf == "") {
                if ($0 !~ /(^|[^A-Za-z0-9_])fn[[:space:]]+[A-Za-z_]/) next
                buf = $0
                start = FNR
                depth = 0
                seen_open = 0
            } else {
                buf = buf " " $0
            }
            scan($0)
            # Closed parameter list, and the item head is complete.
            if (seen_open && depth <= 0) {
                if (buf ~ /\{/ || buf ~ /;[[:space:]]*$/ || buf ~ /->/ || buf ~ /where/) emit()
            }
            # A run-away accumulation means the heuristic lost the shape;
            # drop it rather than swallow the rest of the file.
            if (buf != "" && FNR - start > 40) buf = ""
        }
        END { emit() }
    '
}
