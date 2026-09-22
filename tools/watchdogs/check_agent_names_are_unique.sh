#!/usr/bin/env bash
# Require every agent file under `.claude/agents/` to declare a `name:` that no
# other agent file declares.
#
# An agent's identity is its `name:` frontmatter field, not its path: the tree
# is scanned recursively and the folders are organisation, not addressing. That
# makes the name the only key an invocation resolves against — and a duplicate
# resolves by read order, so one of the two is loaded and the other is
# unreachable, silently. Nothing reports it at load time, and nothing tells the
# session which of the two answered.
#
# The near-miss that paid for this gate: replacing the flat roster with the
# three-family one put thirty agent files under `.claude/agents/`, of which six
# declared a name the other set already had (`dev`, `debugger`, `perf`,
# `reviewer`, `planner`, `coherence`). The new files were the better-specified
# ones, so the six flat predecessors had to go — but nothing in the tree said
# so, and the collision would not have surfaced until an agent answered a
# request with the wrong prompt. The rule asks the `name:` fields as a set, so
# it catches the next rename into an occupied name as well.
#
# A file that declares no `name:` is reported too. It carries no identity to
# collide with — so it is either unaddressable or addressed by a filename this
# gate does not police, and neither is a state the roster should be in.
#
# Scanned: `.claude/agents/**/*.md`, frontmatter only (the block between the
# first two `---` lines). A `name:` in a body is prose.

set -uo pipefail

GATE="check_agent_names_are_unique"
AGENTS=".claude/agents"

# A root that is not there is a caller error, never a pass: a gate asked about a
# tree it could not read is exactly the green-on-nothing this suite exists to
# refuse.
if [ -n "${1:-}" ] && [ ! -d "$1" ]; then
    echo "${GATE}: FAIL — no such root: $1"
    exit 1
fi
ROOT="$(cd "${1:-$(pwd)}" && pwd)"

[ -d "$ROOT/$AGENTS" ] || { echo "${GATE}: SKIPPED — no ${AGENTS} under ${ROOT}"; exit 0; }

# <name>\t<path>, one line per agent file. The name is read from the frontmatter
# and nowhere else; the second `---` closes the search.
declared=$(
    cd "$ROOT" || exit 0
    find "$AGENTS" -name '*.md' -type f -printf '%P\n' 2>/dev/null | sort |
    while IFS= read -r rel; do
        name=$(awk '/^---[[:space:]]*$/ { n++; next } n == 1 && /^name:[[:space:]]*/ { sub(/^name:[[:space:]]*/, ""); gsub(/[[:space:]"]/, ""); print; exit }' "$AGENTS/$rel")
        printf '%s\t%s\n' "${name:-}" "$AGENTS/$rel"
    done
)

if [ -z "$declared" ]; then
    echo "${GATE}: SKIPPED — no agent file under ${AGENTS}"
    exit 0
fi

# Two questions, two lists: a name several files claim, and a file that claims
# none.
duplicates=$(printf '%s\n' "$declared" | awk -F'\t' '
    $1 != "" { sites[$1] = sites[$1] " " $2; count[$1]++ }
    END { for (n in count) if (count[n] > 1) printf "    %s —%s\n", n, sites[n] }' | sort)

anonymous=$(printf '%s\n' "$declared" | awk -F'\t' '$1 == "" { printf "    %s\n", $2 }')

if [ -n "$duplicates$anonymous" ]; then
    echo "${GATE}: FAIL — an agent's name is its identity, and each one must have its own"
    if [ -n "$duplicates" ]; then
        echo "  one name claimed by several files (one of them loads, by read order):"
        printf '%s\n' "$duplicates"
    fi
    if [ -n "$anonymous" ]; then
        echo "  no \`name:\` in the frontmatter:"
        printf '%s\n' "$anonymous"
    fi
    exit 1
fi

echo "${GATE}: OK — $(printf '%s\n' "$declared" | wc -l | tr -d ' ') agents, every name distinct"
