#!/usr/bin/env bash
# Reject a NEW sema pass invoked straight from the pipeline driver instead of
# from a pass table.
#
# CONV-037 / the pipeline contract: a pass that lives in a table declares its
# tier, its `requires` / `forbids` edges, and its gate; it is timed, it is seen
# by the decision journal's observer, and `Pipeline::try_new` refuses the table
# in every build profile if its position violates what it declared. A pass called
# as a statement in `orchestrate.rs` has none of that. Its position is checked by
# nothing, its ordering constraints survive only as prose in the comment above
# it, and `--verbose` may not even list it.
#
# The ten below predate the tables. They are not endorsed — each is a hole, and
# the list exists to stop an eleventh being added silently, which is exactly how
# the ten arrived. Shrinking it is the work; adding to it needs a reason written
# on the line.
#
# What is deliberately NOT scanned: the table files (`*_schedule.rs`). Naming a
# pass is exactly their job — a row is a pass path. What is not flagged inside the
# driver is the call to a table itself (`run_pre_check`, `run_all`,
# `run_blocking_checks`): those ARE the mechanism.

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/2-sema/axle_sema/src/hir_builder/pipeline"

# Passes already invoked directly, each with why it has not moved into a table.
# A name here is debt, not permission.
ALLOWLIST=(
    'synth_dtor::run'                          # post-freeze (fresh ids), pre-check; no prefix, so the scan cannot see it
    'transforms::bound_dispatch::run'           # after instantiation, before the safety walkers
    'transforms::object_sharing::run'           # after bound-dispatch (a direct call proves a hand-over), before the field-cleanup the verdict decides
    'analysis::returns_owned_string::compute'   # before materialize_temps hoists the calls it matches
    'transforms::upsert_idiom::run'             # before string_acquire, so the key clone lands in the miss arm
    'transforms::string_acquire::run'           # reads returns_owned_string; before the hoist erases producer-vs-name
    'transforms::materialize_temps::run'        # before drop_insertion and ffi_string_ownership
    'analysis::ffi_string_ownership::compute'   # needs the pre-async `let x = <native call>` shape
    'analysis::ffi_string_ownership::compute_array_elems'  # after drop_insertion emitted the release it upgrades
    'transforms::async_lowering::run'           # between the checks (natural bodies) and slot_class (final shape)
    'transforms::reach::drop_unjudged'          # before the blocking checks, after the last step that mints a call to an uncalled body; only for a binary of several crates
    'transforms::reach::run'                    # right after async_lowering, whose machines are reached through their creation sites; only when the driver asked for a binary
    'checks::value_trait_use::check'            # E0605, needs the analyses' trait_dispatch_rows
    'checks::trait_field_gate::check'           # E0709, same dependency
    'checks::trait_handle_dispatch::check'      # E0610, same dependency
)

if [[ ! -d "$TARGET" ]]; then
    echo "OK: no sema pipeline directory at ${TARGET} to scan."
    exit 0
fi

# A pass invocation: a `<module>::<pass>::<entry>(` path rooted at one of the
# pipeline's pass namespaces. Matched on one line because a path this short is
# never split by rustfmt — unlike the method chains that made
# the raw-builder gate blind, there is no receiver to break after.
# A pass reaches the driver two ways, and both must be seen. Called directly it
# ends in `(`; handed to the observation wrapper `pass_watch::run_step` it is a
# function *value*, ending in `,` or `)`. Matching only the call form would let
# wrapping a pass hide it from this gate — observable to the journal and invisible
# here, which is the worst of both.
pattern='(transforms|analysis|checks)::[a-z_]+::[a-z_]+[(,)]'

# Driver files only: a `*_schedule.rs` is a table, and a table naming passes is
# the thing this gate wants more of.
drivers=$(find "$TARGET" -name '*.rs' -not -name '*_schedule.rs' 2>/dev/null | sort)
hits=""
if [[ -n "$drivers" ]]; then
    # shellcheck disable=SC2086  # word-splitting the newline-separated file list is intended
    hits=$(grep -EnoH "$pattern" $drivers 2>/dev/null || true)
fi

violations=""
while IFS= read -r hit; do
    [[ -z "$hit" ]] && continue
    # Re-extract the match rather than cutting fields: a Windows path carries its
    # own colons, so `${hit##*:}` lands inside the `::` of the pass path.
    call=$(printf '%s' "$hit" | grep -oE "$pattern" | head -1)
    call="${call%[(,)]}"
    [[ -z "$call" ]] && continue
    # Running a table is the mechanism, not a bypass of it.
    case "$call" in
    # `pass_watch::run_step` is the driver's observation helper, not a pass: it is
    # exempt, while the pass it is handed is matched by the value form above.
    *::transforms_schedule::* | *::run_all | *::run_blocking_checks) continue ;;
    *::pass_watch::run_step) continue ;;
    esac
    listed=0
    for allowed in "${ALLOWLIST[@]}"; do
        if [[ "$call" == "$allowed" ]]; then
            listed=1
            break
        fi
    done
    if [[ $listed -eq 0 ]]; then
        violations+="${hit}"$'\n'
    fi
done <<<"$hits"

if [[ -n "$violations" ]]; then
    echo "sema pass invoked directly from the pipeline driver, outside any pass table:"
    printf '%s' "$violations" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Add a row to the matching table instead (hir_analyses/schedule.rs,"
    echo "hir_passes/transforms_schedule/mod.rs, hir_builder/pipeline/checks_schedule.rs)."
    echo "A row declares its tier, its ordering edges and its gate, and is timed and"
    echo "observed; a statement in the driver declares nothing and is checked by nothing."
    echo
    echo "If the pass genuinely cannot be a row yet, add it to ALLOWLIST in"
    echo "tools/watchdogs/check_pass_is_scheduled.sh with the reason on the same line."
    exit 1
fi

echo "OK: every sema pass under ${TARGET} is either a table row or a listed exception."
