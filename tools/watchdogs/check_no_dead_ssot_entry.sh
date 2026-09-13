#!/usr/bin/env bash
# Reject an entry of a codegen SSOT table that no call site reads.
#
# CONV-005…009 make two tables mandatory: an LLVM label is written in
# `axle_codegen/src/labels.rs` and nowhere else, a diagnostic message in
# `axle_codegen/src/error/msg/` and nowhere else. Both are `pub` items in `pub`
# modules, so `dead_code` never looks at them: when the last site that read an
# entry is deleted, the entry stays, and the next reader of the table believes
# it describes a live emission path.
#
# That is not hypothetical. Thirty-four entries were in that state at once —
# eighteen labels and sixteen messages — some of them naming blocks a lowering
# had stopped emitting several campaigns earlier. Nothing went red, because
# nothing was asking.
#
# What counts as read: the name appearing anywhere under `crates/` outside the
# table's own file or directory. A self-test beside the entry does not count —
# a factory whose only caller is its own test is a factory nothing emits, which
# is exactly the state this gate is for.
#
# The scan is one grep of every candidate name at once, so the cost does not
# grow with the table.
#
# See CONV-005, CONV-006, CONV-008, and the fixtures under
# `tools/watchdogs/fixtures/no_dead_ssot_entry/`.

set -euo pipefail

ROOT="${1:-$(pwd)}"

LABELS="${ROOT}/crates/3-codegen/axle_codegen/src/labels.rs"
MESSAGES="${ROOT}/crates/3-codegen/axle_codegen/src/error/msg"
CRATES="${ROOT}/crates"

if [[ ! -f "$LABELS" && ! -d "$MESSAGES" ]]; then
    echo "OK: no codegen SSOT table under ${ROOT}."
    exit 0
fi

# Every `pub` entry of the two tables, in the rustfmt-formatted shape: the
# visibility and the keyword open the line, so a name mentioned inside a doc
# comment or a body is never collected as a declaration.
declarations() {
    local path="$1"
    [[ -e "$path" ]] || return 0
    grep -rhoE '^pub(\(crate\))? (const|fn) [A-Za-z_][A-Za-z_0-9]*' "$path" --include='*.rs' \
        | awk '{print $NF}'
}

names=$(
    {
        declarations "$LABELS"
        declarations "$MESSAGES"
    } | sort -u
)

if [[ -z "$names" ]]; then
    echo "OK: the codegen SSOT tables declare nothing."
    exit 0
fi

# One alternation over every name, matched word-anchored against the rest of
# the workspace. The two table paths are excluded whole: an entry read only by
# its own neighbour — a self-test, a sibling factory quoting it — is read by
# nothing that emits.
#
# The exclusion is by exact path rather than by `--exclude-dir=msg`, which would
# also drop sema's `error/msg/` and turn a reference living there into a
# false report.
pattern="\\b($(tr '\n' '|' <<<"$names" | sed 's/|$//'))\\b"

readers=$(mktemp)
trap 'rm -f "$readers"' EXIT
find "$CRATES" -name '*.rs' -type f \
    ! -path "$LABELS" \
    ! -path "${MESSAGES}/*" \
    -print >"$readers"

read_names=$(
    xargs -d '\n' -r -a "$readers" grep -hoE "$pattern" 2>/dev/null | sort -u || true
)

dead=$(comm -23 <(printf '%s\n' "$names") <(printf '%s\n' "$read_names"))

if [[ -n "$dead" ]]; then
    echo "SSOT table entries no call site reads:"
    while IFS= read -r name; do
        [[ -z "$name" ]] && continue
        where=$(grep -rlE "^pub(\\(crate\\))? (const|fn) ${name}\\b" \
            "$LABELS" "$MESSAGES" --include='*.rs' 2>/dev/null | head -1)
        printf '  %-44s %s\n' "$name" "${where#"${ROOT}/"}"
    done <<<"$dead"
    echo
    echo "Delete the entry. A label or a message kept for a path that no longer"
    echo "emits tells the next reader of the table that the path is still there."
    exit 1
fi

echo "OK: every codegen SSOT entry is read by a call site."
