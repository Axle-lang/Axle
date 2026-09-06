#!/usr/bin/env bash
# Forbid a `…` span in an `.axle` doc comment that spans a line break.
#
# A doc comment is prose over several lines, so a line break in it is ordinary.
# A line break *inside a backtick span* is not: the span is what names a token
# — a method, a flag, a byte — and a break inside it means the author typed the
# thing itself where they meant to name it. `HttpClient.header`'s doc said
#
#     A `<CR>`, `<LF>` or NUL in either half is refused
#
# with real CR and LF bytes inside the two spans, so the rendered paragraph
# read "A ⏎`, `⏎` or NUL in either half is refused" and named neither
# character. It is the defect `check_no_raw_newline_in_string.sh` holds for a
# `"…"` literal, one region over — and the same author reflex, since both
# forms accept the break silently.
#
# A fenced block inside a doc comment is exempt by design: ``` opens a region
# whose line breaks are what the author asked for, and the closing fence ends
# it. That is the distinction the ledger left open, settled here: prose names,
# a fence shows.
#
# Scanned: every `.axle` tree in the repository — the stdlib surface, the
# sample corpus and the demo programs, since a doc comment is read the same
# wherever it is written.

set -euo pipefail

ROOT="${1:-$(pwd)}"
# `submodule_prunes`: a gate holds this repository's sources, not a
# vendored one's.
# shellcheck source=lib/scan.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/scan.sh"
GATE="check_no_split_backtick_in_doc"

TREES=()
for tree in "${ROOT}/crates/5-stdlib/axle_stdlib/axle" "${ROOT}/crates/4-runtime/axle_runtime/axle" "${ROOT}/tests/samples" "${ROOT}/tests/programs"; do
    [ -d "$tree" ] && TREES+=("$tree")
done

[ "${#TREES[@]}" -gt 0 ] || { echo "${GATE}: SKIPPED — no .axle tree under ${ROOT}"; exit 0; }

# A submodule is another repository's source, held to its own rules — see
# `submodule_prunes` in `lib/scan.sh` for why leaving it in is wrong in both
# directions.
report=$(find "${TREES[@]}" $(submodule_prunes "$ROOT") -name '*.axle' -type f -print0 | xargs -0 -r awk '
    FNR == 1 { in_doc = 0; in_fence = 0; open_line = 0 }
    {
        line = $0
        sub(/\r$/, "", line)

        # A `/**` opens a doc comment; anything else is code or a line
        # comment, and the string gate owns those.
        if (!in_doc) {
            if (line ~ /\/\*\*/) { in_doc = 1; in_fence = 0; open_line = 0 } else { next }
        }

        # A fence toggles the region whose breaks are intended. Counted per
        # line, so an opening and a closing fence on one line cancel out —
        # and a fence line is never prose, so its own three backticks are not
        # a span to weigh.
        fences = gsub(/```/, "", line)
        if (fences % 2 == 1) { in_fence = 1 - in_fence }

        if (!in_fence && fences == 0) {
            # A span left open at the end of a line is a span the next line
            # continues — the break the author did not mean to write.
            if (open_line == 0) {
                ticks = gsub(/`/, "`", line)
                if (ticks % 2 == 1) { open_line = FNR }
            } else {
                printf "%s:%d: %s\n", FILENAME, open_line, "a `…` span opened here is closed on another line"
                open_line = 0
            }
        }

        if (line ~ /\*\//) { in_doc = 0; in_fence = 0; open_line = 0 }
    }
')

if [ -n "$report" ]; then
    echo "${GATE}: FAIL — a \`…\` span in a doc comment spans a line break"
    echo "$report" | sed 's/^/    /'
    echo "    A span names a token, so what is inside it must be the token:"
    echo "    write the byte as an escape (\`\\r\`), or open a \`\`\` fence when"
    echo "    the break is what you meant to show."
    exit 1
fi

echo "${GATE}: OK (every \`…\` span in a doc comment closes on its own line)"
