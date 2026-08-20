# Test-region detector, as an awk program over MANY files at once.
#
# Emits one `file<TAB>start<TAB>end` per test region — the same regions
# `lib/test_boundary.sh` documents, by the same rules. It is handed the whole
# file list and keys its state on `FILENAME`, so a gate scanning the tree pays
# one process rather than one per file. That count is what a watchdog's runtime
# is made of: the tree is ~85 kB of Rust and a fork on Windows costs tens of
# milliseconds, so a per-file probe is two orders of magnitude more expensive
# than the scan it performs.
#
# A region starts at a `#[cfg(test)]` attribute whose next non-attribute,
# non-blank line is a `mod … {` (or at a bare `mod tests {`), and ends at the
# first column-0 `}` after it — every item inside a top-level module is
# indented, so that brace is the module's own.

# A `mod …` declaration opens a body when its line carries the `{`.
# A `mod x;` names a sibling file and leaves this one going.
function opens_body(s) { return s ~ /\{/ }

# Unescaped `"` count on a line, ignoring a `//` comment that starts outside a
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

# Emit the regions of the file whose lines are held in `lines[1..n]` and whose
# in-string map is `instr[]`.
function flush(file, n,   i, j, k, line, start, end) {
    for (i = 1; i <= n; i++) {
        line = lines[i]
        start = 0
        if (line ~ /^[[:space:]]*mod[[:space:]]+tests[[:space:]]*\{/) {
            start = i
        } else if (line ~ /^[[:space:]]*#\[cfg\(test\)\]/) {
            if (line ~ /[[:space:]]mod[[:space:]]/) {
                if (opens_body(line)) start = i
            } else {
                j = i + 1
                while (j <= n && (lines[j] ~ /^[[:space:]]*#\[/ || lines[j] ~ /^[[:space:]]*$/)) j++
                if (j <= n && lines[j] ~ /^[[:space:]]*(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?mod[[:space:]]/ && opens_body(lines[j])) start = i
            }
        }
        if (start == 0) continue
        # Close at the first column-0 "}" — a nested item is indented.
        end = n
        for (k = start + 1; k <= n; k++) {
            if (!instr[k] && lines[k] ~ /^\}/) { end = k; break }
        }
        printf "%s\t%d\t%d\n", file, start, end
        i = end
    }
}

FNR == 1 {
    if (cur != "") flush(cur, count)
    cur = FILENAME
    count = 0
    inraw = 0
    inplain = 0
    delete lines
    delete instr
}

{
    count = FNR
    lines[FNR] = $0
    # Mark the lines that sit inside a multi-line string literal. A test module
    # routinely embeds Axle source, whose own column-0 `}` would otherwise close
    # the region early and expose the rest of the module as production. Two
    # carriers: a raw string (`r#"` … `"#`) and a plain `"` literal spanning
    # lines.
    instr[FNR] = inraw || inplain
    if (inraw) {
        if ($0 ~ /"#/) inraw = 0
    } else if ($0 ~ /r#"/ && $0 !~ /"#/) {
        inraw = 1
    } else if (quote_parity($0)) {
        inplain = !inplain
    }
}

END {
    if (cur != "") flush(cur, count)
}
