#!/usr/bin/env bash
# Test the watchdogs themselves: each gate is run against a fixture that
# violates it (must FAIL) and one that is legitimate (must PASS).
#
# Why this exists. `check_no_burst_builder.sh` was green for months while 68
# raw `cg.mcg.builder` calls sat in codegen: it grepped for
# `cg.mcg.builder.build_` on a single line, and rustfmt splits a long chain
# into `cg.mcg` / `.builder` / `.build_extract_value(…)` across three. The gate
# reported OK because its pattern matched nothing — not because the tree was
# clean. A gate that has never been shown to fail is not a gate; it is a
# comment that costs CI time.
#
# So: a watchdog earns its place in the suite by catching a planted violation.
# Adding a gate means adding its bad/ fixture here. Changing a gate's pattern
# means checking the fixture still fails — that is the whole point.
#
# Fixtures live in `tools/watchdogs/fixtures/<gate-name>/{bad,good}/` and mirror the
# repo path the gate scans (a gate rooted at `crates/3-codegen/axle_codegen/src` needs
# `.../bad/crates/3-codegen/axle_codegen/src/…`), because every gate takes the scan root
# as `$1`.
#
# Usage: bash tools/watchdogs/test_watchdogs.sh

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FIXTURES="${SCRIPT_DIR}/fixtures"

pass=0
fail=0

# expect_gate <result:fail|pass> <gate> <fixture-root> <what>
#   fail = the gate must reject this fixture (exit != 0)
#   pass = the gate must accept it (exit 0)
expect_gate() {
    local expect="$1" gate="$2" root="$3" what="$4"
    local script="${SCRIPT_DIR}/${gate}"

    if [[ ! -x "$script" && ! -f "$script" ]]; then
        echo "  ?? ${gate}: no such gate"
        fail=$((fail + 1))
        return
    fi
    if [[ ! -d "$root" ]]; then
        echo "  ?? ${gate}: missing fixture ${root}"
        fail=$((fail + 1))
        return
    fi

    bash "$script" "$root" >/dev/null 2>&1
    local rc=$?

    if [[ "$expect" == "fail" && $rc -eq 0 ]]; then
        echo "  ✗ ${gate}: accepted a violation it must catch (${what})"
        fail=$((fail + 1))
    elif [[ "$expect" == "pass" && $rc -ne 0 ]]; then
        echo "  ✗ ${gate}: rejected a legitimate form (${what})"
        fail=$((fail + 1))
    else
        echo "  ✓ ${gate}: ${what}"
        pass=$((pass + 1))
    fi
}

echo "== watchdog self-test =="

# check_no_burst_builder — the gate this harness was written for.
expect_gate fail check_no_burst_builder.sh \
    "${FIXTURES}/no_burst_builder/bad_inline" \
    "inline cg.mcg.builder.build_int_add is rejected"
expect_gate fail check_no_burst_builder.sh \
    "${FIXTURES}/no_burst_builder/bad_split" \
    "rustfmt-split chain is rejected (the blind spot that hid 68 calls)"
expect_gate pass check_no_burst_builder.sh \
    "${FIXTURES}/no_burst_builder/good" \
    "the unsafe GEP exception and cg.ir() calls are accepted"

# check_no_into_value_panic — both the value-side (the original hazard) and
# the type-side into_*_type() the pattern was widened to cover must be caught,
# and the fallible expect_*/expect_*_type family must be accepted.
expect_gate fail check_no_into_value_panic.sh \
    "${FIXTURES}/no_into_value_panic/bad_value" \
    "panicking into_int_value() is rejected"
expect_gate fail check_no_into_value_panic.sh \
    "${FIXTURES}/no_into_value_panic/bad_type" \
    "panicking into_int_type() is rejected (the widened type-side coverage)"
expect_gate pass check_no_into_value_panic.sh \
    "${FIXTURES}/no_into_value_panic/good" \
    "the fallible expect_int / expect_int_type family is accepted"

# check_hash_seed_before_use — both ways the seed store goes missing without a
# single line of the codegen prologue changing: the flag written at a lowering
# site (blind to the container templates, which is how the seed stayed zero for
# every HashMap), and the analysis left out of the schedule (never runs, flag
# keeps its unset default). The whole-program writer must be accepted.
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_lowering_writer" \
    "uses_hash_key flipped from an AST-lowering site is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_unscheduled" \
    "the hash_key_usage analysis missing from the schedule is rejected"
expect_gate pass check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/good_analysis_writer" \
    "the whole-program hir_analyses writer is accepted"

echo
echo "== watchdog self-test: ${pass} passed, ${fail} failed =="
[[ $fail -eq 0 ]]
