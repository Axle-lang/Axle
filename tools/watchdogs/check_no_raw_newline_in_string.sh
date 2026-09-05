#!/usr/bin/env bash
# Forbid a double-quoted `.axle` string literal that spans a line break.
#
# The lexer accepts one — its regex is `"([^"\]|\.)*"`, and a newline is
# neither a quote nor a backslash — so `"` + a real line break + `"` lexes as a
# one-character string. What that character *is* then depends on the checkout:
# git stores LF, and `core.autocrlf` expands it to CRLF on Windows. The same
# source therefore builds a different program on two machines, and nothing says
# so.
#
# It is not hypothetical. `axle/net/http.axle`'s `header()` spelled HTTP's
# header terminator that way while `httpreq.axle`'s `renderHead` spelled it
# `"\r\n"` two files over — so on every LF checkout a header the caller added
# ended in a bare LF inside a request whose other lines ended in CRLF. RFC 9112
# requires CRLF; most servers tolerate LF, which is what kept it quiet.
#
# The backtick form is the multi-line literal and is exempt by design — the
# lexer's own comment says it "additionally spans newlines, so a multi-line
# template keeps its breaks". A line break inside one is what the author asked
# for; a line break inside `"…"` is what the author's editor did.

set -euo pipefail

ROOT="${1:-$(pwd)}"
# `submodule_prunes`: a gate holds this repository's sources, not a
# vendored one's.
# shellcheck source=lib/scan.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/scan.sh"
GATE="check_no_raw_newline_in_string"

# The stdlib and the corpus alike: a sample is Axle source too, and one that
# spells a protocol's line terminator as a real line break is a test whose
# subject depends on the checkout. `net/http_loopback_binary_body.axle` wrote
# its response head that way, so the head it served carried no CRLF and the
# client never found its end — a sample red for a reason that had nothing to
# do with what it tests, and this gate looked only at the stdlib.
TREES=()
for tree in "${ROOT}/crates/5-stdlib/axle_stdlib/axle" "${ROOT}/tests/samples" "${ROOT}/tests/programs"; do
    [ -d "$tree" ] && TREES+=("$tree")
done

[ "${#TREES[@]}" -gt 0 ] || { echo "${GATE}: SKIPPED — no .axle tree under ${ROOT}"; exit 0; }

# One pass per file, tracking block comments, so a `"` inside `/** … */` prose
# cannot make a line look unbalanced.
report=$(# A submodule is another repository's source — see `submodule_prunes`.
find "${TREES[@]}" $(submodule_prunes "$ROOT") -name '*.axle' -type f -print0 | xargs -0 -r awk '
    FNR == 1 { in_block = 0; in_tick = 0 }
    {
        line = $0
        sub(/\r$/, "", line)
        in_str = 0
        i = 1
        n = length(line)
        while (i <= n) {
            c   = substr(line, i, 1)
            two = substr(line, i, 2)
            if (in_block) {
                if (two == "*/") { in_block = 0; i += 2 } else { i += 1 }
                continue
            }
            if (in_tick) {
                if (c == "\\") { i += 2; continue }
                if (c == "`")  { in_tick = 0 }
                i += 1
                continue
            }
            if (in_str) {
                if (c == "\\") { i += 2; continue }
                if (c == "\"") { in_str = 0 }
                i += 1
                continue
            }
            if (two == "/*") { in_block = 1; i += 2; continue }
            if (two == "//") { break }
            if (c == "`")  { in_tick = 1; i += 1; continue }
            if (c == "\"") { in_str  = 1; i += 1; continue }
            i += 1
        }
        if (in_str) { printf "%s:%d: %s\n", FILENAME, FNR, substr(line, 1, 100) }
    }
')

if [ -n "$report" ]; then
    echo "${GATE}: FAIL — a \"…\" literal spans a line break; its content depends on the checkout"
    echo "$report" | sed 's/^/    /'
    echo "    Spell the terminator as an escape (\"\r\n\"), the way renderHead does,"
    echo "    or use a backtick literal when the break is what you meant."
    exit 1
fi

echo "${GATE}: OK (no \"…\" literal spans a line break)"
