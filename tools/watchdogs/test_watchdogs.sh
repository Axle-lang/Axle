#!/usr/bin/env bash
# Test the watchdogs themselves: each gate is run against a fixture that
# violates it (must FAIL) and one that is legitimate (must PASS).
#
# Why this exists. A gate here was green for months while 68 raw
# `cg.mcg.builder` calls sat in codegen: it grepped for
# `cg.mcg.builder.build_` on a single line, and rustfmt splits a long chain
# into `cg.mcg` / `.builder` / `.build_extract_value(…)` across three. It
# reported OK because its pattern matched nothing — not because the tree was
# clean. A gate that has never been shown to fail is not a gate; it is a
# comment that costs CI time.
#
# That rule is now `axle_internal_lint`'s `raw-builder-in-codegen`, asked of the
# syntax tree, where a field access is the same access whatever the formatter
# does to it. The lesson stayed here: it is what draws the line between a rule
# that is a property of code and one that is a property of the text around it.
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

# A fifth argument overrides `AXLE_GATE_STRICT` for one case. Strictness says
# "being unable to run the check is itself a failure", which is right for the
# real tree and wrong for a fixture: a fixture's toolchain names are inventions
# and will never be installed, so an accept-fixture asserting a rustc lookup
# can never pass on any machine. Only the accept side needs the override — the
# reject fixtures were each measured to reject on their own textual grounds,
# with strictness on.
expect_gate() {
    local expect="$1" gate="$2" root="$3" what="$4" strict="${5:-${AXLE_GATE_STRICT:-0}}"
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

    AXLE_GATE_STRICT="$strict" bash "$script" "$root" >/dev/null 2>&1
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
# single line of the codegen prologue changing: the flag written at a lowering
# site (blind to the container templates, which is how the seed stayed zero for
# every HashMap), and the analysis left out of the schedule (never runs, flag
# keeps its unset default). The whole-program writer must be accepted.
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_lowering_writer" \
    "uses_hash_key flipped from an AST-lowering site is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_lowering_writer_setter" \
    "uses_hash_key flipped from a lowering site through the setter is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_unscheduled" \
    "the hash_key_usage analysis missing from the schedule is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_prologue_dropped" \
    "a main prologue that no longer stores the seed is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_global_ctor" \
    "a pre-main static initialiser in codegen is rejected"
expect_gate fail check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/bad_codegen_folder_moved" \
    "a codegen tree the gate can no longer find is rejected, not skipped"
expect_gate pass check_hash_seed_before_use.sh \
    "${FIXTURES}/hash_seed_before_use/good_analysis_writer" \
    "the whole-program hir_analyses writer is accepted, direct or through the setter"

# check_release_filed_through_one_door — the ledger grants a release only
# against a backing somebody vouched for, and one function does the vouching.
# A producer that claims on its own can grant a release on storage this body
# never obtained, which is the defect the origin was introduced to refuse. Two
# bad fixtures, one per half of the door (the claim, the origin), and a good
# one that pins what must stay accepted: the door itself, the `own` parameter's
# pre-walk origin, the displaced field value offered to a reader that owes its
# release at another block, and a test module seeding the ledger directly.
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_claim" \
    "a claim filed outside the door is rejected"
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_originate" \
    "an origin stated outside the door is rejected"
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_register" \
    "a scope entry registered with no claim outside the doors is rejected"
expect_gate fail check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/bad_audit_trace" \
    "an ownership trace printed outside release_audit is rejected"
expect_gate pass check_release_filed_through_one_door.sh \
    "${FIXTURES}/release_filed_through_one_door/good" \
    "the door, the two justified sites, and a test module"

# check_pass_is_scheduled — the gate's whole value is that a *new* hand-placed
# pass is rejected while the ones that predate the tables are not. Both fixtures
# are needed to pin that: the bad one adds a pass in each spelling beside a listed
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

# The module inventories are gated in Rust now: `axle_doccheck`'s
# `stale-inventory` check, whose reject/accept pair is a unit test beside it
# (`crates/7-dev/axle_doccheck/src/checks/inventory.rs`). A generated page has
# no shell gate of its own.

# check_web_sites_ship_security_headers — every site under web/apps/ carries
# nosniff, a referrer policy and frame-ancestors in static/_headers, and passes
# the shared CSP to SvelteKit.
expect_gate fail check_web_sites_ship_security_headers.sh "${FIXTURES}/web_sites_ship_security_headers/bad_no_headers" "a site with no static/_headers is rejected"
expect_gate fail check_web_sites_ship_security_headers.sh "${FIXTURES}/web_sites_ship_security_headers/bad_no_nosniff" "a _headers file without nosniff is rejected"
expect_gate fail check_web_sites_ship_security_headers.sh "${FIXTURES}/web_sites_ship_security_headers/bad_no_csp"     "a vite config that does not pass the shared csp is rejected"
expect_gate pass check_web_sites_ship_security_headers.sh "${FIXTURES}/web_sites_ship_security_headers/good"           "a site with the headers and the csp is accepted"

# check_workflows_pin_actions_by_commit — an external action named by a tag or a
# branch can be re-pointed under the job that runs it; a full commit SHA cannot,
# and a dependabot entry is what moves the pin.
expect_gate fail check_workflows_pin_actions_by_commit.sh "${FIXTURES}/workflows_pin_actions_by_commit/bad_tag"                 "an action named by a tag is rejected"
expect_gate fail check_workflows_pin_actions_by_commit.sh "${FIXTURES}/workflows_pin_actions_by_commit/bad_branch_in_composite" "an action named by a branch in a composite action is rejected"
expect_gate fail check_workflows_pin_actions_by_commit.sh "${FIXTURES}/workflows_pin_actions_by_commit/bad_no_dependabot"      "pins with no dependabot entry to move them are rejected"
expect_gate pass check_workflows_pin_actions_by_commit.sh "${FIXTURES}/workflows_pin_actions_by_commit/good"                   "SHA pins, a local action and a dependabot entry are accepted"

# check_workflows_hold_least_privilege — a workflow-level `contents: write` is
# inherited by every job, and a branch name substituted into a `run:` script is
# executed. The accepted form keeps the write on the publishing job and passes
# the ref through `env:`.
expect_gate fail check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/bad_top_level_write"     "a workflow-level contents: write is rejected"
expect_gate fail check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/bad_ref_in_run"           "github.ref_name inside a run block is rejected"
expect_gate fail check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/bad_ref_in_inline_run"    "github.head_ref inside an inline run is rejected"
expect_gate fail check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/bad_package_fetched_at_run_time" "pnpm dlx in an inline run is rejected"
expect_gate fail check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/bad_npx_in_run_block"             "npx inside a run block is rejected"
expect_gate pass check_workflows_hold_least_privilege.sh "${FIXTURES}/workflows_hold_least_privilege/good"                      "a job-level write and a ref passed through env are accepted"

# check_no_native_keyword — the retired spelling of the C boundary. The good
# fixture also plants the word in prose (the Rust shims still live in
# `native/`), because a gate that greps the bare word would reject every
# module comment that names that directory.
expect_gate fail check_no_native_keyword.sh     "${FIXTURES}/no_native_keyword/bad"     'a retired native fn / native struct declaration is rejected'
expect_gate fail check_no_native_keyword.sh     "${FIXTURES}/no_native_keyword/bad_split" 'the retired spelling split across two lines is rejected'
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

# check_layers — R-01…R-09. The `bad_path_dep` fixture is the one that matters:
# every in-workspace edge is a `path = "…"`, so a gate matching only the bare
# dependency key would check nothing at all in this repo while reporting OK on
# every crate. The `good` fixture plants the forbidden name in
# `[build-dependencies]` and `[dev-dependencies]`, neither of which is a
# layering edge, so a whole-manifest grep fails it.
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_bare_key"     "an upward dependency named as a bare key is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_path_dep"     "the same edge spelled as a path under a renamed key is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_dotted_workspace_key"     "the dotted \`axle_sema.workspace = true\` form is rejected — the spelling every dependency here uses"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_unlisted_crate_climbs"     "a crate the rule table does not name is still checked, and its upward edge rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_passes_reach_lowering"     "a pass crate naming the lowering is rejected, though both sit in one layer"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_shared_vocabulary_reads_ast"     "the shared sema vocabulary naming the AST is rejected, though the edge descends"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_core_reaches_llvm"     "the neutral core naming the LLVM kernel is rejected, though both sit in one layer"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_interval_reaches_kernel"     "the interval algebra naming the sema kernel is rejected, though both sit in one layer"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_vocabulary_reaches_kernel"     "the vocabulary of the HIR naming the sema kernel is rejected, though the edge descends"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_model_reaches_exports"     "the model of a program naming a library's export blob is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_vocabulary_reaches_journal"     "the vocabulary of the HIR naming the decision journal is rejected"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_link_reaches_back_end"     "the link naming the LLVM kernel is rejected, though the edge descends"
expect_gate fail check_layers.sh     "${FIXTURES}/layers/bad_lowering_reaches_driver"     "the lowering naming its driver is rejected, though both sit in one layer"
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
expect_gate pass check_layer_declaration.sh     "${FIXTURES}/layer_declaration/good_wrapped"     "a declaration wrapped onto a second line is read whole, and prose after it is not"
expect_gate pass check_layer_declaration.sh     "${FIXTURES}/layer_declaration/good_wrapped_crlf"     "a declaration checked out with CRLF line endings is read the same way"
expect_gate fail check_layer_declaration.sh     "${FIXTURES}/layer_declaration/bad_lib_unreadable"     "a [lib] crate whose src/lib.rs is not where the gate reads is refused, not skipped"
expect_gate fail check_layer_declaration.sh     "${FIXTURES}/layer_declaration/bad_named_only_in_prose"    "an edge named only in prose after the declaration is not declared"

# check_no_manual_full_hir_walk — the stricter sibling of the wildcard gate, and
# the one whose must-reject case is easy to get wrong: the bad fixture
# enumerates EVERY arm, so nothing about it is non-exhaustive. What is wrong is
# that it re-rolls the descent skeleton `axle_hir::visitor` owns, and the only
# difference between the two fixtures is whether the uninteresting arms delegate
# to `walk_hir_stmt_mut`. A gate that keyed on the wildcard, or on the arm count,
# would pass both.
expect_gate fail check_no_manual_full_hir_walk.sh     "${FIXTURES}/no_manual_full_hir_walk/bad_rerolled_skeleton"     "a fully-enumerated walk that descends itself is rejected"
expect_gate pass check_no_manual_full_hir_walk.sh     "${FIXTURES}/no_manual_full_hir_walk/good_delegates"     "the same coverage delegating descent to walk_hir_stmt_mut is accepted"
expect_gate pass check_no_manual_full_hir_walk.sh     "${FIXTURES}/no_manual_full_hir_walk/good_exhaustive_classifier"     "an exhaustive classifier that binds no loop body is not a walk"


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
expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_two_of_three"     "a build line naming two of the three archives is rejected"
expect_gate pass check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/good_all_three"     "a build line naming every archive is accepted, cargo xwin included"
expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_installer_ships_two"     "an installer manifest laying down a subset is rejected — no CI job installs a package"
expect_gate pass check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/good_single_rebuild"     "a targeted single-archive rebuild is accepted"
expect_gate fail check_staticlib_set_is_complete.sh     "${FIXTURES}/staticlib_set_is_complete/bad_manifest_comment"     "a profile comment documenting a subset recipe is rejected — rule 1 skipped the manifest, rule 2 strips comments"
expect_gate fail check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/bad"    "archives left behind by a toolchain bump are reported, though they still link"
expect_gate pass check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/good"   "a set built entirely by the pinned toolchain is accepted"
expect_gate fail check_staticlib_toolchain_is_pinned.sh       "${FIXTURES}/staticlib_toolchain_is_pinned/bad_nested"       "a --target build nests one level deeper, and the walk reaches it"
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
# Strictness off for this one only: the fixture's `tools/scripts/build-libs.sh` names a
# dated nightly, which is a rustup name no fixture can make present. Under
# strict, "not installed" is a failure — so this case would report red on every
# machine and say nothing about the gate.
expect_gate pass check_toolchain_llvm_matches.sh     "${FIXTURES}/toolchain_llvm_matches/good_matched"     "a dated nightly carrying the linked LLVM major is accepted" 0
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_type"                   "a kernel source naming HirProgram is rejected (R-09)"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep"                    "a kernel Cargo.toml depending on axle_hir is rejected (R-09)"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_kind"                   "a kernel source naming HirExprKind is rejected — a word-anchored HirExpr missed it"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep_table"              "a [dependencies.axle_hir] table is rejected — the crate names the table, not a line in it"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_dep_platform"           "a [target.'cfg(windows)'.dependencies] axle_hir is rejected"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_policy"                 "a kernel reading axle_common::limits is rejected — the dependency is allowed, the layout half is not"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_policy_word"            "a kernel reading the word intrinsic table is rejected — only axle_common::word is mechanism"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_policy_transitive"      "a mechanism module of axle_common importing limits is rejected — the kernel inherits the edge"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_kernel_missing"         "a listed kernel the gate cannot find is a failure, not a skip"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_core_names_hir"         "the neutral core naming a HIR type is rejected (R-09)"
expect_gate fail check_l0_purity.sh                        "${FIXTURES}/l0_purity/bad_interval_names_hir"     "the interval algebra naming a HIR type is rejected (R-09)"
expect_gate pass check_l0_purity.sh                        "${FIXTURES}/l0_purity/good"                      "a comment naming the consumer crate is prose, not a dependency"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_numeric"       "a TBAA node label factory taking a numeric id is rejected"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_numeric_split" "the same factory is rejected with its signature split across lines"
expect_gate fail check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/bad_stray_prefix"  "a second producer of the TBAA prefix is rejected"
expect_gate pass check_no_local_id_in_metadata_label.sh    "${FIXTURES}/no_local_id_in_metadata_label/good"              "a name-keyed factory, and an id-keyed *value* label beside it, are accepted"

# check_program_tables_pushed_through_one_door — `HirProgram`'s three id
# tables are `pub` vectors, and the write-once contract they carry is that an
# id is the table length at the push, minted by `push_*` alone. A direct
# `.push` on the field is the write that can compute its own id. The good
# fixture holds the door itself, a caller going through it, and a test module
# pushing directly — a test builds fixtures and is not the pipeline.
expect_gate fail check_program_tables_pushed_through_one_door.sh \
    "${FIXTURES}/program_tables_pushed_through_one_door/bad_direct_push" \
    "a sema pass pushing straight onto program.functions is rejected"
expect_gate fail check_program_tables_pushed_through_one_door.sh \
    "${FIXTURES}/program_tables_pushed_through_one_door/bad_split_push" \
    "the same push after rustfmt breaks the receiver chain across lines is rejected"
expect_gate fail check_program_tables_pushed_through_one_door.sh \
    "${FIXTURES}/program_tables_pushed_through_one_door/bad_reorder" \
    "a retain on program.functions renumbers ids already handed out and is rejected"
expect_gate fail check_program_tables_pushed_through_one_door.sh \
    "${FIXTURES}/program_tables_pushed_through_one_door/bad_bulk_append" \
    "a bulk extend onto program.functions appends ids nobody minted and is rejected"
expect_gate pass check_program_tables_pushed_through_one_door.sh \
    "${FIXTURES}/program_tables_pushed_through_one_door/good" \
    "the door in axle_hir, a caller through push_*, a test module's direct push, and a program reached through an unnamed binding (the stated limit) are accepted"

expect_gate fail check_agent_names_are_unique.sh \
    "${FIXTURES}/agent_names_are_unique/bad_duplicate" \
    "a name declared by two agent files is rejected — one of them would load, by read order"
expect_gate fail check_agent_names_are_unique.sh \
    "${FIXTURES}/agent_names_are_unique/bad_anonymous" \
    "an agent file that declares no name is rejected"
expect_gate pass check_agent_names_are_unique.sh \
    "${FIXTURES}/agent_names_are_unique/good" \
    "distinct names in two different folders are accepted — the scan is recursive, the folders are organisation"

# check_int_to_ptr_sites — a rule about *code*, not text, so this gate runs the
# `int_to_ptr_sites` lint pass rather than grepping (a comment naming the call,
# and a receiver rustfmt split across lines, are exactly what a scan gets wrong).
# The bad fixture plants a new site in codegen; the good one keeps the call
# inside an allow-listed door.
expect_gate fail check_int_to_ptr_sites.sh \
    "${FIXTURES}/int_to_ptr_sites/bad" \
    "a new codegen \`int_to_ptr\` site is rejected"
expect_gate pass check_int_to_ptr_sites.sh \
    "${FIXTURES}/int_to_ptr_sites/good" \
    "an allow-listed door keeps its \`int_to_ptr\`"

# check_platform_cross — the skip probe must ask the toolchain the build uses,
# not rustup's default. The shims under `fixtures/platform_cross/bin` answer the
# DEFAULT toolchain with every cross target installed and the pinned one with
# none, and a cross `cargo` with E0463. A gate that probes the default reaches
# cargo and reports red; one that asks the pinned toolchain reads the target as
# missing and exits 0. Strictness off: on a fixture machine the target genuinely
# is absent, and a skip is the expected outcome (`AXLE_GATE_STRICT=1` would turn
# it into a failure, which the real CI run already exercises).
# The shims are copied and made executable: a checkout that drops the mode bit
# leaves files `PATH` lookup skips, and the gate would then run against the real
# rustup and pass without ever meeting the fixture.
platform_cross_shims="$(mktemp -d)"
cp "${FIXTURES}/platform_cross/bin/"* "${platform_cross_shims}/"
chmod +x "${platform_cross_shims}/"*
if AXLE_GATE_STRICT=0 PATH="${platform_cross_shims}:${PATH}" \
        bash "${SCRIPT_DIR}/check_platform_cross.sh" >/dev/null 2>&1; then
    echo "  ✓ check_platform_cross.sh: a target missing from the pinned toolchain reads SKIPPED"
    pass=$((pass + 1))
else
    echo "  ✗ check_platform_cross.sh: reported red for a target the pinned toolchain lacks"
    fail=$((fail + 1))
fi
rm -rf "${platform_cross_shims}"

# Coverage is reported, not asserted: a gate with no fixture is not a failure,
# it is an unpaid debt, and printing the number is what keeps it from being
# forgotten. Silence here would read as "every gate is tested".
gates=$(cd "$SCRIPT_DIR" && ls check_*.sh 2>/dev/null | wc -l)
# `check_platform_cross` is driven directly above (it needs a PATH shim, not a
# scan root), so the `expect_gate` grep below cannot see it; naming it here
# keeps the reported coverage ratio true.
covered=$( { grep -oE 'expect_gate (fail|pass) [a-z0-9_]+\.sh' "${BASH_SOURCE[0]}" \
    | awk '{print $3}'; echo 'check_platform_cross.sh'; } | sort -u | wc -l)

echo
echo "== watchdog self-test: ${pass} passed, ${fail} failed =="
echo "== fixture coverage: ${covered}/${gates} gates have fixtures =="
[[ $fail -eq 0 ]]
