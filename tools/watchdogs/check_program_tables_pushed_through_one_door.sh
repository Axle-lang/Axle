#!/usr/bin/env bash
# Hold `HirProgram`'s id tables to their one minting door.
#
# `HirProgram::{functions, types, globals}` are `pub` vectors addressed by
# `FunctionId.0` / `TypeId.0` / `GlobalId.0`. The write-once contract they
# carry (CONV-027) is append-only, not frozen: `push_function` / `push_type` /
# `push_global` mint the id from the table length, so a push after the name
# tables freeze moves no id already handed out — `synth_destructors` and
# `machine_lowering` rely on exactly that. What the contract forbids is the
# write that bypasses the door. Two shapes do: an append the door did not
# make — `.push`, and the bulk forms `.extend` / `.append` / `.splice`, which
# are worse, since they carry whatever `id` the producer left on each element
# and there is not even an id computation for a reader to spot — and a
# rearrangement of slots already handed out (`retain` / `remove` / `insert` /
# `truncate` / `pop` / `resize` / `swap` / `reverse` / `sort` / `dedup` / …),
# the slot shift every consumer of the index reads as corruption with nothing
# red.
#
# The property is one of *the call*, so the rule is on the call: outside
# `axle_hir` (the door's home, and the crate whose own tests build fixtures)
# no production line pushes onto one of the three fields. Test regions are
# excluded — a unit test assembling a `HirProgram` by hand is a fixture, not
# the pipeline.
#
# What this gate reads, and what it does not. A vector named `types` or
# `functions` exists on other carriers too (`ModuleCg::functions`, the stdlib
# build's metadata tables), so the receiver is part of the pattern: the
# program is reached as `program`, `prog`, `hir`, `hir_program`, or through a
# `.program` field (`ctx.program`). Two shapes are therefore outside this
# gate's sight: a `HirProgram` bound to some other name, and the field
# destructured out of its carrier (`let HirProgram { functions, .. } = p;`,
# after which `functions.push(f)` names no program at all). Both limits are
# stated here rather than widened into a pattern that would flag every
# `types.push` in the tree — a gate that cries wolf is a gate somebody
# silences.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
GATE="check_program_tables_pushed_through_one_door"

# The receiver, then the field, then the push. Read over a **joined window**
# rather than a line: rustfmt breaks a long receiver chain as
#
#     ctx.program
#         .functions
#         .push(f);
#
# and a line-shaped pattern sees none of the three halves together. The rule
# is written against what the file looks like after `cargo fmt`.
OPS='push|append|extend|extend_from_slice|splice|insert|remove|swap_remove|pop|retain|retain_mut|truncate|clear|resize|resize_with|split_off|swap|reverse|rotate_left|rotate_right|fill|sort|sort_by|sort_by_key|sort_by_cached_key|sort_unstable|sort_unstable_by|sort_unstable_by_key|dedup|dedup_by|dedup_by_key|drain'
PATTERN="(^|[^A-Za-z0-9_])(program|prog|hir|hir_program)[[:space:]]*[.][[:space:]]*(functions|types|globals)[[:space:]]*[.][[:space:]]*(${OPS})[[:space:]]*[(]"

# Emit `file:line:joined` for every three-line window whose join matches and
# whose last line carries the `push(` — one report per push, keyed on the
# line a reader will look at. A comment line is blanked before it joins, so
# prose naming the forbidden shape two lines above a real call is not read
# into that call, and prose alone matches nothing. The result then goes
# through the same production filter a plain grep's would.
scan_joined_window() {
    local pattern="$1" root="$2"
    [[ -d "$root" ]] || return 0
    find "$root" -name '*.rs' -type f -print0 2>/dev/null |
        xargs -0 -r awk -v pat="$pattern" -v ops="$OPS" '
            FNR == 1 { p2 = ""; p1 = "" }
            {
                line = $0
                if (line ~ /^[[:space:]]*(\/\/|\*)/) line = ""
                joined = p2 " " p1 " " line
                if (line ~ ("(" ops ")[[:space:]]*[(]") && joined ~ pat) printf "%s:%d:%s\n", FILENAME, FNR, joined
                p2 = p1; p1 = line
            }' 2>/dev/null
}

hits=$(
    while IFS= read -r src; do
        case "$src" in
            */crates/0-base/axle_hir/src) continue ;;
        esac
        scan_joined_window "${PATTERN}" "${src}"
    done < <(workspace_src_dirs "$ROOT") |
        filter_production_hits |
        grep -vE '^[^:]+:[0-9]+:[[:space:]]*(//|\*)' || true
)

if [[ -n "$hits" ]]; then
    echo "${GATE}: FAIL — a program id table is mutated directly:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Go through 'HirProgram::push_function' / 'push_type' / 'push_global'."
    echo "They mint the id from the table length, which is what keeps an"
    echo "append from moving an id already handed out; a push that computes"
    echo "its own id, or a removal or reorder, shifts every slot after it,"
    echo "and nothing reports the shift."
    exit 1
fi

echo "${GATE}: OK (every program id table changes through its push_* door)."
exit 0
