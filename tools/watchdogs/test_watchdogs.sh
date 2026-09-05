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
# A gate that cannot perform its check must say so by failing, not by passing:
# a fixture asserted to be rejected must not be accepted because the machine
# happens to lack a toolchain, and a harness that let that through would report
# green over a check that never ran. Gates that have no such mode ignore it.
export AXLE_GATE_STRICT=1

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

# check_object_emit_is_confined — the backend call, in both formatted shapes,
# and the two places allowed to make it. The gate exists because a split build
# reused the pass pipeline's machine and wrote its object inline, skipping the
# verification every other emit path does.
expect_gate fail check_object_emit_is_confined.sh \
    "${FIXTURES}/object_emit_is_confined/bad_inline" \
    "an inline machine.write_to_file(...) is rejected"
expect_gate fail check_object_emit_is_confined.sh \
    "${FIXTURES}/object_emit_is_confined/bad_split" \
    "the rustfmt-split chain is rejected too"
expect_gate pass check_object_emit_is_confined.sh \
    "${FIXTURES}/object_emit_is_confined/good" \
    "the kernel's door and its one Axle-side caller are accepted"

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

# check_no_raw_newline_in_string — a `"…"` literal that spans a line break is
# one character whose identity is the checkout's, not the author's. The two
# accepted shapes are the escape and the backtick form, and the scanner has to
# tell a `"//"` literal from a comment to say so.
expect_gate fail check_no_raw_newline_in_string.sh     "${FIXTURES}/no_raw_newline_in_string/bad_spanning_literal"     "a double-quoted literal spanning a line break is rejected"
expect_gate pass check_no_raw_newline_in_string.sh     "${FIXTURES}/no_raw_newline_in_string/good_escape"     "an escaped terminator is accepted, and a \"//\" literal is not read as a comment"
expect_gate pass check_no_raw_newline_in_string.sh     "${FIXTURES}/no_raw_newline_in_string/good_backtick"     "a multi-line backtick template is accepted"

# check_handle_release_is_compiler_owned — the two directions the two
# releases collapse back into one. A Closeable handle class with no
# `__release` gets no teardown stamped at all, so the box is never freed and
# nothing goes red; a `close()` shim that still hands the slot back frees it
# twice, since the compiler now stamps its own. The correct pair — a
# resource-only `close`, a registration-only `__release` — must be accepted.
expect_gate fail check_handle_release_is_compiler_owned.sh \
    "${FIXTURES}/handle_release_is_compiler_owned/bad_no_release" \
    "a Closeable handle class with no __release is rejected"
expect_gate fail check_handle_release_is_compiler_owned.sh \
    "${FIXTURES}/handle_release_is_compiler_owned/bad_close_releases" \
    "a close() shim that hands the registry slot back is rejected"
expect_gate pass check_handle_release_is_compiler_owned.sh \
    "${FIXTURES}/handle_release_is_compiler_owned/good" \
    "a resource-only close beside a registration-only __release is accepted"

# check_env_read_is_primed — the two ways a `getenv` escapes the single-threaded
# window: a third caller that reads on its own, and a reader `spawn` stopped
# priming. Both leave the read on whichever thread reaches it first, racing a
# `setenv` that frees the string underneath it.
expect_gate fail check_env_read_is_primed.sh     "${FIXTURES}/env_read_is_primed/bad_third_reader"     "a module reading the environment outside the primed readers is rejected"
expect_gate fail check_env_read_is_primed.sh     "${FIXTURES}/env_read_is_primed/bad_unprimed"     "a reader spawn no longer primes is rejected"
expect_gate pass check_env_read_is_primed.sh     "${FIXTURES}/env_read_is_primed/good"     "two readers, both primed before the first spawn, are accepted"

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

# check_release_filed_through_one_door — the ledger grants a release only
# against a backing somebody vouched for, and one function does the vouching.
# A producer that claims on its own can grant a release on storage this body
# never obtained, which is the defect the origin was introduced to refuse. Two
# bad fixtures, one per half of the door (the claim, the origin), and a good
# one that pins what must stay accepted: the door itself, the `own` parameter's
# pre-walk origin, the field-alias promotion that owes its release at another
# block, and a test module seeding the ledger directly.
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_claim" \
    "a claim filed outside the door is rejected"
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_originate" \
    "an origin stated outside the door is rejected"
expect_gate pass check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/good" \
    "the door, the two justified sites, and a test module"

# check_no_hir_fact_call_in_codegen — the same rule read at the CALL. Its
# siblings ask where a helper is declared, so a `fn(&HirExpr) -> fact` hosted in
# L0 passes all of them and is still codegen deriving a fact from HIR shape when
# codegen calls it. Two bad fixtures, one per spelling: the bare call and the
# path-qualified one a gate keyed on the type name would miss. The good fixture
# pins what must stay accepted — reading the stamped field, asking a `&HirType`
# (a type is data codegen must read), and the shape helper inside a test module.
expect_gate fail check_no_hir_fact_call_in_codegen.sh \
    "${FIXTURES}/no_hir_fact_call_in_codegen/bad_call" \
    "a bare of_operand(&HirExpr) call from codegen is rejected"
expect_gate fail check_no_hir_fact_call_in_codegen.sh \
    "${FIXTURES}/no_hir_fact_call_in_codegen/bad_qualified" \
    "the path-qualified spelling of the same call is rejected"
expect_gate pass check_no_hir_fact_call_in_codegen.sh \
    "${FIXTURES}/no_hir_fact_call_in_codegen/good" \
    "a read of the stamped field, a &HirType question, and a test-module use"

# check_hir_read_is_confined — the same lesson as check_no_burst_builder, on a
# different field: `cg.hir` is written three ways once rustfmt has had it, and
# a gate that knows only the first is blind to two thirds of the tree. One bad
# fixture per formatted shape. The good fixture pins what must stay accepted:
# the `read/` surface (where opening the HIR is the point), the allowlisted
# addressing layer, and a doc comment that names the access it replaced.
#
# The `bad_indices` pair extends the same rule to `cg.indices` - the tables
# derived from that same HIR. One violation in a lowerer, and one sitting
# directly beside the exempt `self.indices = ` write, because an exemption
# written per-file rather than per-statement turns the carrier's own module
# into the address any lowerer can be moved to in order to escape the gate.
expect_gate fail check_hir_read_is_confined.sh \
    "${FIXTURES}/hir_read_is_confined/bad_inline" \
    "inline cg.hir.uses_simd is rejected"
expect_gate fail check_hir_read_is_confined.sh \
    "${FIXTURES}/hir_read_is_confined/bad_split" \
    "rustfmt-split chain with .hir alone on a line is rejected"
expect_gate fail check_hir_read_is_confined.sh \
    "${FIXTURES}/hir_read_is_confined/bad_chain_head" \
    "chain broken after cg.hir is rejected (this shape hid a real read)"
expect_gate fail check_hir_read_is_confined.sh \
    "${FIXTURES}/hir_read_is_confined/bad_indices" \
    "cg.indices opened in a lowerer, and a read beside the exempt write"
expect_gate pass check_hir_read_is_confined.sh \
    "${FIXTURES}/hir_read_is_confined/good" \
    "read/, the addressing layer, doc comments naming .hir, and the table's write"

# check_pass_is_scheduled — the gate's whole value is that a *new* hand-placed
# pass is rejected while the ten that predate the tables are not. Both fixtures
# are needed to pin that: the bad one adds a twelfth pass beside a listed
# exception (so a gate that merely counted, or that allowlisted by file, would
# pass it), and the good one includes a *table* file naming an unlisted pass —
# because a table naming passes is the thing this gate wants more of, and a gate
# that scanned the tables would reject the mechanism it is defending.
expect_gate fail check_pass_is_scheduled.sh     "${FIXTURES}/pass_is_scheduled/bad"     "a new pass invoked from the driver is rejected"
expect_gate pass check_pass_is_scheduled.sh     "${FIXTURES}/pass_is_scheduled/good"     "listed exceptions, table drivers and rows inside a table file are accepted"

# check_facade_delegates — its awk patterns name the spelling of the C
# boundary, so the gate goes blind the day that spelling moves: it matched
# `native fn` after every `.axle` had become `extern "C" fn`, and reported OK
# over a tree it was no longer reading. These two fixtures are what tells
# "found nothing" from "looks for nothing"; the good one also plants a
# stateful class, whose crossing is its own and not a façade duplicate.
expect_gate fail check_facade_delegates.sh     "${FIXTURES}/facade_delegates/bad"     'a facade re-declaring its module free fn crossing is rejected'
expect_gate pass check_facade_delegates.sh     "${FIXTURES}/facade_delegates/good"     'a delegating facade, and a stateful class own crossing, are accepted'

# check_no_native_keyword — the retired spelling of the C boundary. The good
# fixture also plants the word in prose (the Rust shims still live in
# `native/`), because a gate that greps the bare word would reject every
# module comment that names that directory.
expect_gate fail check_no_native_keyword.sh     "${FIXTURES}/no_native_keyword/bad"     'a retired native fn / native struct declaration is rejected'
expect_gate pass check_no_native_keyword.sh     "${FIXTURES}/no_native_keyword/good"     'extern "C" declarations, and the word native in prose, are accepted'

# check_no_raw_ptr_outside_unsafe — the fixtures also pin the gate's CONTRACT:
# `$1` is the repo root, as it is for every gate here, and the scan path is
# appended. A version taking `$1` as the scan directory behaves identically
# from the repo root, so only a fixture catches the difference — it would scan
# the fixture's top level, match nothing, and pass its own must-reject case.
expect_gate fail check_no_raw_ptr_outside_unsafe.sh \
    "${FIXTURES}/no_raw_ptr_outside_unsafe/bad" \
    "an unconfined \`as ptr\` cast is rejected"
expect_gate pass check_no_raw_ptr_outside_unsafe.sh \
    "${FIXTURES}/no_raw_ptr_outside_unsafe/good" \
    "casts inside unsafe, and \`as ptr\` in comments, are accepted"

# check_no_format_in_diag — the pattern used to require the `format!(` to be
# left open at end of line, so it only ever saw messages long enough for
# rustfmt to wrap. A short message inline on one line is exactly as
# un-centralised, and was invisible. Both shapes are planted; the factory
# module itself, and a `format!` that builds a value rather than a message,
# must stay accepted.
expect_gate fail check_no_format_in_diag.sh \
    "${FIXTURES}/no_format_in_diag/bad_multi_line" \
    "a wrapped diagnostic format! body is rejected"
expect_gate fail check_no_format_in_diag.sh \
    "${FIXTURES}/no_format_in_diag/bad_single_line" \
    "a one-line diagnostic format! body is rejected (the shape the pattern missed)"
expect_gate pass check_no_format_in_diag.sh \
    "${FIXTURES}/no_format_in_diag/good" \
    "the msg factory module, and a value-building format!, are accepted"

# check_no_inline_ll_label — two independent holes. The pattern knew only
# `format!`-minted labels, so a label spelled as a bare literal at the builder
# call passed; and the scan root stopped at `axle_codegen/src`, so every label
# the kernel mints sat outside the scan entirely. The good fixture pins both
# legitimate vocabularies: `labels::LL_*` / `ll_*(…)` on the codegen side, and
# a file-local `const` in the kernel, which cannot reach `axle_codegen::labels`
# under R-09.
expect_gate fail check_no_inline_ll_label.sh \
    "${FIXTURES}/no_inline_ll_label/bad_bare_literal" \
    "a bare string-literal label at the builder call is rejected"
expect_gate fail check_no_inline_ll_label.sh \
    "${FIXTURES}/no_inline_ll_label/bad_kernel_dir" \
    "an inline label minted in the kernel is rejected (the dir hole)"
expect_gate pass check_no_inline_ll_label.sh \
    "${FIXTURES}/no_inline_ll_label/good" \
    "the labels table, and the kernel's file-local label consts, are accepted"

# check_no_hir_stmt_walk_wildcard — the wildcard is one spelling of a
# non-exhaustive walk, not the thing itself. Rewriting a flagged `match` as a
# run of `if let HirStmtKind::…` arms removes the wildcard and keeps the hole:
# falling off the end of the chain skips a later variant exactly as `_ => {}`
# did, and the wildcard scanner has nothing to scan. Both spellings are
# planted. The good fixture separates a walk from a router — two arms naming
# one loop kind claims no coverage — and accepts the visitor, whose descent is
# exhaustive by construction.
expect_gate fail check_no_hir_stmt_walk_wildcard.sh \
    "${FIXTURES}/no_hir_stmt_walk_wildcard/bad_match_wildcard" \
    "a statement walk closed by a wildcard arm is rejected"
expect_gate fail check_no_hir_stmt_walk_wildcard.sh \
    "${FIXTURES}/no_hir_stmt_walk_wildcard/bad_if_let_chain" \
    "the same walk as an if-let chain is rejected (no wildcard to find)"
expect_gate pass check_no_hir_stmt_walk_wildcard.sh \
    "${FIXTURES}/no_hir_stmt_walk_wildcard/good" \
    "a targeted router, and a visitor riding walk_hir_stmt, are accepted"

# check_no_inline_abi_symbol — `__axle_*` was the only convention the pattern
# knew, so the `llvm.*` intrinsic surface sat outside it: the same kind of
# name under the same kind of contract, and LLVM does rename them across
# releases. The `format!`-built bad fixture is the one that matters — the
# suffix is the overload, so a spelling minted at the emit site can pick the
# wrong one for its operand type, which links and then miscompiles.
expect_gate fail check_no_inline_abi_symbol.sh \
    "${FIXTURES}/no_inline_abi_symbol/bad_runtime_symbol" \
    "an inline __axle_* runtime symbol is rejected"
expect_gate fail check_no_inline_abi_symbol.sh \
    "${FIXTURES}/no_inline_abi_symbol/bad_llvm_intrinsic" \
    "an llvm.* intrinsic minted at the emit site is rejected, fixed or format!-built"
expect_gate pass check_no_inline_abi_symbol.sh \
    "${FIXTURES}/no_inline_abi_symbol/good" \
    "the labels table, and call sites naming both tables, are accepted"

# check_no_temporal_marker — the gate had no fixture at all, and its audit-ID
# shape `[A-Z]-[0-9][0-9]` cannot tell an audit tag from `R-01`…`R-09`, the
# permanent layering rules ARCHITECTURE.md is written in. The exemption is what
# needs proving in both directions: a rule ID alone is fine, and a rule ID does
# not buy silence for a real marker sharing its line.
expect_gate fail check_no_temporal_marker.sh \
    "${FIXTURES}/no_temporal_marker/bad_sprint_marker" \
    "a sprint-dated comment is rejected"
expect_gate fail check_no_temporal_marker.sh \
    "${FIXTURES}/no_temporal_marker/bad_marker_beside_a_rule_id" \
    "a TODO sharing a line with R-04 is still rejected"
expect_gate pass check_no_temporal_marker.sh \
    "${FIXTURES}/no_temporal_marker/good" \
    "a comment citing the permanent layering rules is accepted"

# check_test_module_is_last — the gate that keeps the OTHER gates honest, so
# both blind spots it was written for must be caught, and a legitimate file
# whose test module embeds Axle source (raw and plain string literals, whose
# own column-0 `fn` / `}` must not read as Rust items) must be accepted.
expect_gate fail check_test_module_is_last.sh     "${FIXTURES}/test_module_is_last/bad_trailing_item"     "an item after the test module is rejected (fuse_entries.rs: 650 lines uncounted)"
expect_gate fail check_test_module_is_last.sh     "${FIXTURES}/test_module_is_last/bad_mid_file_helper"     "a mid-file #[cfg(test)] helper module is rejected (thread.rs: 400 lines uncounted)"
expect_gate pass check_test_module_is_last.sh     "${FIXTURES}/test_module_is_last/good"     "a trailing test module embedding Axle source in string literals is accepted"

# check_layers — R-01…R-08. The `bad_path_dep` fixture is the one that matters:
# every in-workspace edge is a `path = "…"`, so a gate matching only the bare
# dependency key would check nothing at all in this repo while reporting OK on
# every crate. The `good` fixture plants the forbidden name in
# `[build-dependencies]` and `[dev-dependencies]`, neither of which is a
# layering edge, so a whole-manifest grep fails it.
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_bare_key"     "an upward dependency named as a bare key is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_path_dep"     "the same edge spelled as a path under a renamed key is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_dotted_workspace_key"     "the dotted `axle_sema.workspace = true` form is rejected — the spelling every dependency here uses"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_unlisted_crate_climbs"     "a crate the rule table does not name is still checked, and its upward edge rejected"
expect_gate pass check_layers.sh     "${FIXTURES}/layers/good"     "dev- and build-dependencies on a higher layer are accepted"

# check_layer_declaration — R-07. `bad_stale` is the fixture that matters: the
# header is present, well-formed, and wrong. A gate checking only that the two
# lines exist accepts it, and the declaration then rots exactly the way any
# unverified comment does — which is the difference between a rule and a
# decoration. The `good` fixture carries a dev-dependency the header does not
# name, because a test edge is not a layering edge and a whole-manifest scan
# would wrongly demand it.
expect_gate fail check_layer_declaration.sh     "${FIXTURES}/layer_declaration/bad_missing"     "a lib.rs with no layer declaration is rejected"
expect_gate fail check_layer_declaration.sh     "${FIXTURES}/layer_declaration/bad_stale"     "a declaration that omits a real manifest edge is rejected"
expect_gate pass check_layer_declaration.sh     "${FIXTURES}/layer_declaration/good"     "a matching declaration, with a dev-dependency left unnamed, is accepted"

# check_no_manual_full_hir_walk — the stricter sibling of the wildcard gate, and
# the one whose must-reject case is easy to get wrong: the bad fixture
# enumerates EVERY arm, so nothing about it is non-exhaustive. What is wrong is
# that it re-rolls the descent skeleton `axle_hir::visitor` owns, and the only
# difference between the two fixtures is whether the uninteresting arms delegate
# to `walk_hir_stmt_mut`. A gate that keyed on the wildcard, or on the arm count,
# would pass both.
expect_gate fail check_no_manual_full_hir_walk.sh     "${FIXTURES}/no_manual_full_hir_walk/bad_rerolled_skeleton"     "a fully-enumerated walk that descends itself is rejected"
expect_gate pass check_no_manual_full_hir_walk.sh     "${FIXTURES}/no_manual_full_hir_walk/good_delegates"     "the same coverage delegating descent to walk_hir_stmt_mut is accepted"

# check_no_hir_walker_in_codegen — the must-reject case is a signature spelled
# with a *qualified* node type. `&axle_hir::HirExpr` is the same signature as
# `&HirExpr`, and matching only the bare name left the gate looking for nothing:
# such predicates were already living in that hole. The accepted fixture is
# the shape the ALLOWLIST names — a read of stamped scalars, deriving nothing.
expect_gate fail check_no_hir_walker_in_codegen.sh     "${FIXTURES}/no_hir_walker_in_codegen/bad_qualified_path"     "a shape fact derived through a qualified HIR type is rejected"
expect_gate fail check_no_hir_walker_in_codegen.sh     "${FIXTURES}/no_hir_walker_in_codegen/bad_split_signature"     "the same fact is rejected with the signature broken across lines, as rustfmt breaks one"
expect_gate pass check_no_hir_walker_in_codegen.sh     "${FIXTURES}/no_hir_walker_in_codegen/good_stamped_read"     "an allowlisted predicate over stamped scalar fields is accepted"

# check_staticlib_set_is_complete — the reject case is the line that shipped:
# two of three archives, in a CI job that links programs. A single `-p` is a
# targeted rebuild and must stay accepted, or the gate forbids the recipe
# CLAUDE.md gives for a stale runtime.
expect_gate fail check_no_raw_newline_in_string.sh     "${FIXTURES}/no_raw_newline_in_string/bad_sample_head"     "a spanning literal in the sample corpus is rejected, not only in the stdlib"

# check_no_split_backtick_in_doc — the neighbour of the gate above, one region
# over: prose names a token inside a `…` span, so a break inside one means the
# author typed the token instead of naming it. A fence is the exemption, and
# its own three backticks must not read as a span.
expect_gate fail check_no_split_backtick_in_doc.sh     "${FIXTURES}/no_split_backtick_in_doc/bad_split_span"     "a doc-comment span carrying the real CR and LF it means to name is rejected"
expect_gate pass check_no_split_backtick_in_doc.sh     "${FIXTURES}/no_split_backtick_in_doc/good_wrapped"     "the same sentence with the bytes written as escapes is accepted"
expect_gate pass check_no_split_backtick_in_doc.sh     "${FIXTURES}/no_split_backtick_in_doc/good_fenced"     "a fenced block's breaks, and the fence's own backticks, are accepted"

expect_gate fail check_object_emit_is_confined.sh     "${FIXTURES}/object_emit_is_confined/bad_ufcs"     "the UFCS spelling TargetMachine::write_to_file(machine, …) is rejected"

# check_lld_invocation_is_confined — its neighbour, one stage later. Two ways
# back to a subprocess or past the door: a second caller reaching the shim's C
# symbol (which skips the poison flag), and a `Command::new` naming a linker
# again (which puts lld-link back on the user's PATH). The accepted half is the
# discriminating one: the Unix `cc` driver is not a linker, and a comment or a
# test naming the symbol is prose.
expect_gate fail check_lld_invocation_is_confined.sh     "${FIXTURES}/lld_invocation_is_confined/bad_second_caller"     "a second caller reaching the LLD shim directly is rejected"
expect_gate fail check_lld_invocation_is_confined.sh     "${FIXTURES}/lld_invocation_is_confined/bad_spawns_linker"     "spawning lld-link.exe again is rejected"
expect_gate fail check_lld_invocation_is_confined.sh     "${FIXTURES}/lld_invocation_is_confined/bad_spawns_linker_across_lines"     "the same spawn after rustfmt breaks the call across lines is rejected"
expect_gate pass check_lld_invocation_is_confined.sh     "${FIXTURES}/lld_invocation_is_confined/good"     "the door, the cc driver, and the symbol named in a comment and a test are accepted"
expect_gate fail check_handle_release_is_compiler_owned.sh     "${FIXTURES}/handle_release_is_compiler_owned/bad_via_trait"     "a handle class closeable through a trait that extends Closeable is rejected without __release"

expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_two_of_three"     "a build line naming two of the three archives is rejected"
expect_gate pass check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/good_all_three"     "a build line naming every archive is accepted, cargo xwin included"
expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_installer_ships_two"     "an installer manifest laying down a subset is rejected — no CI job installs a package"
expect_gate pass check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/good_single_rebuild"     "a targeted single-archive rebuild is accepted"
expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_manifest_comment"     "a profile comment documenting a subset recipe is rejected — rule 1 skipped the manifest, rule 2 strips comments"
expect_gate fail check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/bad"    "archives left behind by a toolchain bump are reported, though they still link"
expect_gate pass check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/good"   "a set built entirely by the pinned toolchain is accepted"
expect_gate fail check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/bad_nested"       "a --target build nests one level deeper, and that is the set that ships"
expect_gate fail check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/bad_deps_orphan"  "an un-hashed orphan under deps/ is searched first and shadows the fresh archive"

# check_toolchain_llvm_matches — the gate for a break nothing else reports. A
# toolchain whose LLVM has moved past the linked one still produces archives
# that link (they carry native COFF beside the bitcode), so the build and the
# corpus both stay green while cross-language LTO silently stops inlining the
# runtime. The undated-nightly case is the same failure one `rustup update`
# away.
expect_gate fail check_toolchain_llvm_matches.sh     "${FIXTURES}/toolchain_llvm_matches/bad_undated_nightly"     "an undated nightly for the staticlibs is rejected"
expect_gate fail check_toolchain_llvm_matches.sh     "${FIXTURES}/toolchain_llvm_matches/bad_llvm_mismatch"     "a toolchain whose LLVM differs from the linked one is rejected"
expect_gate fail check_toolchain_llvm_matches.sh     "${FIXTURES}/toolchain_llvm_matches/bad_nightly_disagrees"     "an image ARG naming a different nightly than the build recipe is rejected"
expect_gate pass check_toolchain_llvm_matches.sh     "${FIXTURES}/toolchain_llvm_matches/good_matched"     "a dated nightly carrying the linked LLVM major is accepted"

# check_no_std_in_runtime_leaf — the ratchet on the binary floor. Both ways a
# `std` entry point comes back: the qualified call, and the grouped
# `use std::{env, ptr}` that a path-shaped pattern reads straight past. The
# accepted half matters as much: `use std::{mem, ptr}` is core's spelled
# through std, a seam header naming what it replaces is prose, and a test
# module may spawn a thread — a gate that rejected those would be switched off.
expect_gate fail check_no_std_in_runtime_leaf.sh     "${FIXTURES}/no_std_in_runtime_leaf/bad_qualified"     "std::time::Instant / std::thread::sleep in the runtime leaf are rejected"
expect_gate fail check_no_std_in_runtime_leaf.sh     "${FIXTURES}/no_std_in_runtime_leaf/bad_grouped"     "a grouped use std::{env, ptr} is rejected — the shape rustfmt writes on its own"
expect_gate fail check_no_std_in_runtime_leaf.sh     "${FIXTURES}/no_std_in_runtime_leaf/bad_grouped_across_lines"     "the same group after rustfmt breaks it past the line width is rejected"
expect_gate pass check_no_std_in_runtime_leaf.sh     "${FIXTURES}/no_std_in_runtime_leaf/good"     "core::time::Duration, use std::{mem, ptr}, a seam comment and a test-module spawn are accepted"
expect_gate pass check_no_std_in_runtime_leaf.sh     "${FIXTURES}/no_std_in_runtime_leaf/good_grouped_across_lines"     "a legitimate multi-line group stays accepted — widening the read must not flag every split import"

expect_gate fail check_every_subject_has_a_producer.sh     "${FIXTURES}/every_subject_has_a_producer/bad"     "an askable axis no pass ever files is rejected (TailCall shipped this way)"
expect_gate pass check_every_subject_has_a_producer.sh     "${FIXTURES}/every_subject_has_a_producer/good"     "an enumeration whose every variant is filed is accepted"

# --- The three CONV rules cited most often, and the layering rule the kernel
# --- split rests on. Each was enforced for the life of the repository without
# --- ever having been shown to reject anything.
expect_gate fail check_no_unwrap.sh                        "${FIXTURES}/no_unwrap/bad"                        "a .unwrap() rustfmt split onto its own line is still caught"
expect_gate pass check_no_unwrap.sh                        "${FIXTURES}/no_unwrap/good"                       ".unwrap_or*, a documented .expect, and .unwrap() in a test module are accepted"
expect_gate fail check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/bad"                  "panic! / unreachable! / todo! / unimplemented! / .expect(\"\") are rejected"
expect_gate pass check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/good"                 "a typed error, an .expect naming its invariant, and debug_assert! are accepted"
expect_gate fail check_no_unwrap.sh                        "${FIXTURES}/no_unwrap/bad_derived_target"         "a crate no hand-written target list named is still audited"
expect_gate fail check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/bad_derived_target"   "a crate no hand-written target list named is still audited"
expect_gate pass check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/exempt_ok"            "the allowlisted panic in a const initialiser is a build failure, not a crash"
expect_gate fail check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/exempt_stale"         "an allowlist entry matching nothing is reported instead of silently kept"
expect_gate fail check_no_panic_family.sh                  "${FIXTURES}/no_panic_family/exempt_neighbour"     "the allowlist exempts one line, not the file that holds it"
expect_gate fail check_no_dummy_span.sh                    "${FIXTURES}/no_dummy_span/bad"                    "a production Span::dummy() is rejected"
expect_gate pass check_no_dummy_span.sh                    "${FIXTURES}/no_dummy_span/good"                   "Span::RuntimeSynth in production and Span::dummy() in tests are accepted"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_type"                   "a kernel source naming HirProgram is rejected (R-09)"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep"                    "a kernel Cargo.toml depending on axle_hir is rejected (R-09)"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_kind"                   "a kernel source naming HirExprKind is rejected — a word-anchored HirExpr missed it"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep_table"              "a [dependencies.axle_hir] table is rejected — the crate names the table, not a line in it"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep_platform"           "a [target.'cfg(windows)'.dependencies] axle_hir is rejected"
expect_gate pass check_l0_purity.sh                        "${FIXTURES}/l0_purity/good"                       "a comment naming the consumer crate is prose, not a dependency"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_numeric"       "a TBAA node label factory taking a numeric id is rejected"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_numeric_split" "the same factory is rejected with its signature split across lines"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_stray_prefix"  "a second producer of the TBAA prefix is rejected"
expect_gate pass check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/good"              "a name-keyed factory, and an id-keyed *value* label beside it, are accepted"

# check_visibility_decided_once — the gate exists because the two halves of the
# ladder *did* drift: a field was answered by its rung while a method was
# answered by its name. The bad fixture is rustfmt-split, since a second
# resolver arrives already formatted and a gate that knows only the joined
# expression would greet it as clean. The good fixture pins the one companion
# that must stay accepted: the refusal's wording names every rung to say who is
# admitted, and it runs only after the resolver has already decided.
expect_gate fail check_visibility_decided_once.sh \
    "${FIXTURES}/visibility_decided_once/bad_second_resolver" \
    "a rustfmt-split second reading of the ladder is rejected"
expect_gate pass check_visibility_decided_once.sh \
    "${FIXTURES}/visibility_decided_once/good" \
    "the resolver itself, and the message factory that words its refusal"

# check_memory_writer_invalidates — the bad fixture is rustfmt-split, because
# that is the shape a real one arrives in: `cg.ir()` on one line and `.memset(`
# on the next, which a gate keyed on the joined call would greet as clean. The
# good fixture pins both halves of the rule: the facade that calls the kernel,
# and a caller going through it.
expect_gate fail check_memory_writer_invalidates.sh \
    "${FIXTURES}/memory_writer_invalidates/bad_raw_write" \
    "a rustfmt-split raw memset is rejected"
expect_gate pass check_memory_writer_invalidates.sh \
    "${FIXTURES}/memory_writer_invalidates/good" \
    "the facade itself, and a caller that goes through it"

# Coverage is reported, not asserted: a gate with no fixture is not a failure,
# it is an unpaid debt, and printing the number is what keeps it from being
# forgotten. Silence here would read as "every gate is tested".
gates=$(cd "$SCRIPT_DIR" && ls check_*.sh 2>/dev/null | wc -l)
covered=$(grep -oE 'expect_gate (fail|pass) [a-z0-9_]+\.sh' "${BASH_SOURCE[0]}" \
    | awk '{print $3}' | sort -u | wc -l)

echo
echo "== watchdog self-test: ${pass} passed, ${fail} failed =="
echo "== fixture coverage: ${covered}/${gates} gates have fixtures =="
[[ $fail -eq 0 ]]
