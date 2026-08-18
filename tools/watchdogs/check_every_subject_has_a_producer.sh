#!/usr/bin/env bash
# Every askable decision axis is answered by at least one pass.
#
# `axle_hir::decision::Subject` is the axis a reader queries on
# (`axle_why --target not:tail`). A variant nobody ever files is a question
# that returns empty forever — and empty is exactly what a *satisfied* query
# looks like, so the reader concludes "no refusals here" when the truth is
# "nobody wrote any down".
#
# That is not hypothetical. `Subject::TailCall` and `Subject::ParameterAbi`
# both shipped with no producer at all: asking why a recursion was not turned
# into a loop, or why a pointer parameter carried no `noalias`, answered
# nothing at all — while the schedule-level observer cheerfully reported the
# pass as having "no opportunity in this program".
#
# So: a variant added to `Subject` must be filed somewhere in `axle_sema`
# before it can be asked about. The gate reads the enumeration out of the
# definition rather than carrying its own list, because a hand-kept list is
# the same failure one level up.
#
# `PassEffect` is exempt: it is filed by the schedule observer for every pass,
# from `pass_watch.rs`, and that one site answers for all of them.

set -euo pipefail

ROOT="${1:-$(pwd)}"
SUBJECT_DEF="${ROOT}/crates/0-base/axle_hir/src/decision/subject.rs"
PRODUCERS="${ROOT}/crates/2-sema/axle_sema/src"

if [[ ! -f "$SUBJECT_DEF" ]]; then
    echo "cannot read the Subject definition at ${SUBJECT_DEF}"
    exit 1
fi

# The variants, taken from the `pub enum Subject { … }` body: a leading
# capital at one indent level, up to the closing brace.
variants=$(
    awk '/^pub enum Subject \{/{f=1; next} f && /^\}/{exit} f' "$SUBJECT_DEF" |
        grep -oE '^    [A-Z][A-Za-z]*,' | tr -d ' ,'
)

if [[ -z "$variants" ]]; then
    echo "no Subject variants parsed out of ${SUBJECT_DEF} — the gate would pass vacuously"
    exit 1
fi

orphans=""
for v in $variants; do
    # `PassEffect` is the observer's own, filed once for every pass.
    [[ "$v" == "PassEffect" ]] && continue
    if ! grep -rqF "Subject::${v}" "$PRODUCERS" --include='*.rs'; then
        orphans="${orphans}${v}"$'\n'
    fi
done

if [[ -n "$orphans" ]]; then
    echo "Subject variants no pass ever files:"
    printf '%s' "$orphans" | sed 's/^/  [ORPHAN] Subject::/'
    echo
    echo "A reader can ask about each of these and will always get an empty"
    echo "answer, which is indistinguishable from 'nothing was refused here'."
    echo "File the verdict from the pass that decides it — both outcomes, not"
    echo "only the refusal — or remove the variant."
    exit 1
fi

echo "OK: every Subject variant is filed by at least one pass in ${PRODUCERS}."
