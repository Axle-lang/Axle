//! Integration tests for the axle CLI pipeline.
//!
//! Split into focused modules under `integration/`; this file only
//! wires them together so each concern stays independently readable:
//!
//! - [`support`] — shared path / header helpers, the single-sample
//!   compile-to-exe, analysis-outcome matching, and the `live_log`
//!   console stream.
//! - [`ir_text`] — readers over the emitted IR as text: a basic block, a
//!   function body, a symbol's call sites, the post-call failure checks.
//!   Re-exported through [`support`] so a guard reaches them at one door.
//! - [`scratch`] — the RAII owner that removes a compiled test exe on
//!   every exit path, panics included.
//! - [`parallel`] — the core-count-derived worker pool, the
//!   process-wide permit ceiling, and `parallel_map`.
//! - [`samples`] — the dynamic `tests/samples/{compile_pass,compile_fail}`
//!   harnesses (the executable language contract), fanned out across the
//!   pool.
//! - [`doc_blocks`] — every fenced `axle` block of `docs/public` that is a
//!   complete program compiles, and every block carrying a `✗ E0NNN` marker
//!   fails with that code: the half `axle_doccheck` does not run.
//! - [`stdin_waits`] — a program fed line by line: what it reads, and that its
//!   other tasks run while one waits for the standard input.
//! - [`stdlib_uses`] — `use std::…` resolution checks + the multi-crate
//!   workspace build+run smoke test.
//! - [`profiles`] — `[profile]` governing the build level (observed through
//!   the emitted LLVM, not a banner) and the `[package] axle` version pin,
//!   driven through the real executable.
//! - [`profile_deadline`] — `axle profile` returns on its deadline for a
//!   program that never exits, on the project path.
//! - [`profile_features`] — `axle profile --features` profiles the port the
//!   features select, and not the one they do not.
//! - [`profile_catch`] — a call after a `catch` is recorded under the function
//!   that caught, not under the callee that threw.
//! - [`fmt_json`] — `axle fmt --json` prints a report for an empty run and for a
//!   manifest it cannot read.
//! - [`incremental_workspace`] — `axle build --incremental` on the multi-crate
//!   path, driven through the real executable: one pair of builds per fact in
//!   the cache key, each asserting a skip or a rebuild.
//! - [`root_extern_lib`] — the library a single-crate project's own
//!   `extern "C" from "…"` block names reaches the link line. The corpus
//!   could only ever check the parser's half: a sample that linked a real
//!   library would be testing the machine's linker, so the test asks for one
//!   that does not exist and reads the name back out of the failure.
//! - [`examples_build`] — every project under `examples/` builds through the
//!   real executable and starts: a program that loops stays alive past a grace
//!   period, one that returns returns zero.
//! - [`workspace_trait_default`] — a class of one crate that declares a trait
//!   of another and omits a defaulted method is built and run through a trait
//!   typed receiver: the default body, not an abort, answers.
//! - [`realias_matrix`] — the reassignment matrix, counted: `a = c` moves one
//!   name, and every buffer it leaves behind is released at most once. The
//!   `tests/samples` half of the matrix asserts the crash; this half asserts
//!   the number, which is the only witness a leak has.
//! - [`ownership_journeys`] — every kind of owned value sent down every route it
//!   can take, one test a pair: read back right, and released once but for the
//!   blocks the pair is known to leak.
//! - [`loop_turns`] — every loop that stores one owner into another, run for zero
//!   to four turns: the second turn is where a release written once runs twice.
//! - [`alloc_balanced`] — every sample marked `// ALLOC_BALANCED` releases
//!   exactly what it allocates. The corpus asserts exit codes, which a leak
//!   does not change and a double free only sometimes does; this is the
//!   reading that sees both.
//! - [`check_build_agreement`] — every program of a generated (type shape x construct) matrix
//!   that `check` accepts lowers to LLVM IR at `-O0` and `-O2`; a known-divergence table
//!   fails when it is stale as well as when it is short.
//! - [`check_deep`] — `axle check --deep` through the real executable.
//! - [`emit`] — the `--emit={llvm,bitcode,hir,decisions}` artefact checks.
//! - [`ports`] — the target a build was asked for is the one whose source
//!   reached codegen, and every refusal a declared port buys stays one.
//! - [`nonneg_upper_bound`] — the IR-text guard for the full-interval
//!   `nonneg_values` upper bound (masked/induction index, not just sign).
//! - [`fast_float_reduction`] — the `@float(fast)`-gated float accumulator
//!   reduction's IR-shape guard (vectorized main loop + horizontal fold
//!   vs. the un-annotated scalar control).
//! - [`refcount_nullability`] — the refcount inc/dec null-check elision
//!   IR guard (`Shared<T>` vs. `Nullable<Shared<T>>`).
//! - [`nonneg_div_zero_guard`] — the divisor-zero trap's IR guard on the
//!   nonneg→unsigned `/`/`%` path (`>= 0` does not imply `!= 0`).
//! - [`signed_div_overflow_clause_ir`] — the signed division guard drops its
//!   `INT_MIN / -1` clause when either operand is proven `>= 0`.
//! - [`nonneg_div_pow2`] — the nonneg-driven `/`/`%` power-of-two IR guard
//!   (bare `lshr`/`and` vs. the signed `ashr` sign-correction bias).
//! - [`hir_well_formed`] — stable-toolchain mirror of the fuzz HIR
//!   structural oracle (I-SEMA-3 / I-SEMA-5) over the `compile_pass`
//!   corpus, with planted-violation non-vacuity proofs.
//! - [`stdlib_meta_roundtrip`] — stable mirror of `fuzz_hir_meta_roundtrip`
//!   pinning bincode roundtrip stability on the real embedded metadata.
//! - [`ptr_index_ir`] — `buf[k]` on a `ptr<T>` emits an element GEP off
//!   the loaded pointer, with no `inttoptr` provenance round trip.
//! - [`assume_utility_ir`] — an `llvm.assume` reaches only the call whose
//!   callee tests the parameter, read off the pre-`run_passes` module.
//! - [`container_acquire_ir`] — the per-call-site container element
//!   acquisition, asserted by *counting* the emitted clones: zero on a
//!   producer argument (handed over), exactly one on a surviving name.
//! - [`string_temp_release_ir`] — an owned `string` that nothing binds, and one
//!   handed to a stdlib method that only reads it, both still get their
//!   `axle_string_free`; the leak they guard is invisible in an exit code.
//! - [`field_string_reclaim_ir`] — a `string` field's *superseded* value is
//!   released on a rebind, and only where the program proved it safe: the
//!   owning class frees, the literal-storing one must not, and the one whose
//!   new value reads the old one must not.
//! - [`trait_producer_reclaim_hir`] — a call through a trait-typed receiver
//!   counts as a producer only when every declarer hands its result over, so
//!   the element store that displaces a child releases it for the fresh trait
//!   and releases nothing for the one with an aliasing declarer.
//! - [`fused_entries_ir`] — a scalar key/value pair is laid out as one array of
//!   entries, and a pointer key declines; a layout decision computes the same
//!   answers either way, so it is read off the instance's field list.
//! - [`return_summary_tail_ir`] — a function's return summary covers **both**
//!   return carriers; the pair fails in opposite directions without it, and the
//!   unsound half is invisible to the run corpus.
//! - [`native_malloc_import_keeps_allocator_attrs_ir`] — a native binding of a
//!   catalogued symbol shares the allocator's declaration and its attributes,
//!   and adds none of its own parameter facts to it.
//! - [`unzeroed_alloc_while_fill_ir`] — a buffer a counted `while` loop fills
//!   completely is allocated without the zero-fill, and one read first keeps it.
//! - [`unzeroed_array_ir`] — whether an array allocation clears its slots is
//!   stated by the allocator it calls: `calloc`, or `malloc` with no clearing pass.
//! - [`shared_alloc_fold_keeps_noalias_ir`] — the cache calls the native-leaf
//!   fold leaves behind `axle_shared_alloc` keep the catalogue's attributes.
//! - [`string_builder_grow_ir`] — the shipped `StringBuilder` grows with an
//!   explicit copy: the outlined tail is in the module and no buffer grow is.
//! - [`short_trip_vectorize_ir`] — a counting `while` whose limit parameter every
//!   call site keeps below the vector floor carries `vectorize.enable = false`,
//!   and its twin with a wide limit carries no such hint.
//! - [`fma_inline_on_fma_target_ir`] — a vector `fma` lowers to `llvm.fma` when the
//!   compiled target has FMA and keeps the runtime kernel when it does not, and
//!   rounds once on both builds.
//! - [`cli_build`] — the harness the target-option tests build through: one
//!   source, the flags under test, the process's own output.
//! - [`target_option_help`] — `help` as the value of `--target`, `--target-cpu`
//!   and `--target-features` lists what the option takes, and a feature entry
//!   LLVM would have skipped is refused with the spelling that was meant.
//! - [`autovec_lane_operators_ir`] — the shifts, negations, remainders, conversions
//!   and comparisons against a literal the vector rewrite builds are whole-vector
//!   instructions in every lane type, and a conversion with no packed instruction
//!   stays a scalar loop.

#[path = "integration/super_raise.rs"]
mod super_raise;
#[path = "integration/support.rs"]
mod support;

#[path = "integration/ir_text.rs"]
mod ir_text;

#[path = "integration/scratch.rs"]
mod scratch;

#[path = "integration/cli_build.rs"]
mod cli_build;

#[path = "integration/parallel.rs"]
mod parallel;

#[path = "integration/run.rs"]
mod run;

#[path = "integration/samples.rs"]
mod samples;

#[path = "integration/doc_blocks.rs"]
mod doc_blocks;

#[path = "integration/opt_floor_equivalence.rs"]
mod opt_floor_equivalence;

#[path = "integration/check_build_agreement.rs"]
mod check_build_agreement;

#[path = "integration/check_deep.rs"]
mod check_deep;

#[path = "integration/stdin_waits.rs"]
mod stdin_waits;
#[path = "integration/stdlib_uses.rs"]
mod stdlib_uses;

#[path = "integration/emit.rs"]
mod emit;

#[path = "integration/ports.rs"]
mod ports;

#[path = "integration/cold_annotation_ir.rs"]
mod cold_annotation_ir;

#[path = "integration/extern_export_convention_ir.rs"]
mod extern_export_convention_ir;

#[path = "integration/collection_growth_alloc.rs"]
mod collection_growth_alloc;

#[path = "integration/collection_growth_ir.rs"]
mod collection_growth_ir;

#[path = "integration/simd_isel_asm.rs"]
mod simd_isel_asm;

#[path = "integration/tbaa_o3.rs"]
mod tbaa_o3;

#[path = "integration/tbaa_tagless_class_ir.rs"]
mod tbaa_tagless_class_ir;

#[path = "integration/lane_access_alias_tag_ir.rs"]
mod lane_access_alias_tag_ir;

#[path = "integration/tbaa_type_identity_ir.rs"]
mod tbaa_type_identity_ir;

#[path = "integration/array_copy_checked_ir.rs"]
mod array_copy_checked_ir;
#[path = "integration/array_length_range_ir.rs"]
mod array_length_range_ir;
#[path = "integration/branch_outline_ir.rs"]
mod branch_outline_ir;
#[path = "integration/index_exactness_ir.rs"]
mod index_exactness_ir;
#[path = "integration/narrow_constant_division_ir.rs"]
mod narrow_constant_division_ir;
#[path = "integration/precheck_width_ir.rs"]
mod precheck_width_ir;
#[path = "integration/string_byte_length_ir.rs"]
mod string_byte_length_ir;
#[path = "integration/word_access_tbaa_ir.rs"]
mod word_access_tbaa_ir;

#[path = "integration/alloc_stats.rs"]
mod alloc_stats;

#[path = "integration/alloc_stats_live.rs"]
mod alloc_stats_live;

#[path = "integration/list_pop.rs"]
mod list_pop;

#[path = "integration/realias_matrix.rs"]
mod realias_matrix;

#[path = "integration/alloc_balanced.rs"]
mod alloc_balanced;

#[path = "integration/array_producer_release.rs"]
mod array_producer_release;

#[path = "integration/field_packing_ir.rs"]
mod field_packing_ir;

#[path = "integration/inlined_child_ir.rs"]
mod inlined_child_ir;

#[path = "integration/atomic_inline_ir.rs"]
mod atomic_inline_ir;

#[path = "integration/atomic_ordering_ir.rs"]
mod atomic_ordering_ir;

#[path = "integration/indexed_struct_field_ir.rs"]
mod indexed_struct_field_ir;

#[path = "integration/synchronized_monitor_ir.rs"]
mod synchronized_monitor_ir;

#[path = "integration/array_element_align_ir.rs"]
mod array_element_align_ir;

#[path = "integration/float_div_ieee_ir.rs"]
mod float_div_ieee_ir;

#[path = "integration/f32_round_to_int_ir.rs"]
mod f32_round_to_int_ir;

#[path = "integration/inclusive_range_latch_ir.rs"]
mod inclusive_range_latch_ir;

#[path = "integration/gather_unroll_boost_ir.rs"]
mod gather_unroll_boost_ir;
#[path = "integration/libm_errno_only_ir.rs"]
mod libm_errno_only_ir;
#[path = "integration/lifetime_marker_floor_ir.rs"]
mod lifetime_marker_floor_ir;
#[path = "integration/loop_hint_audit_ir.rs"]
mod loop_hint_audit_ir;
#[path = "integration/loop_hoist_method_call_ir.rs"]
mod loop_hoist_method_call_ir;
#[path = "integration/remainder_index_ir.rs"]
mod remainder_index_ir;
#[path = "integration/return_summary_ir.rs"]
mod return_summary_ir;
#[path = "integration/string_concat_fold_ir.rs"]
mod string_concat_fold_ir;

#[path = "integration/net_zero_pair_ir.rs"]
mod net_zero_pair_ir;

#[path = "integration/last_drop_ir.rs"]
mod last_drop_ir;

#[path = "integration/shared_unwind_arm_ir.rs"]
mod shared_unwind_arm_ir;

#[path = "integration/bool_store_width_ir.rs"]
mod bool_store_width_ir;

#[path = "integration/index_access_visibility_ir.rs"]
mod index_access_visibility_ir;

#[path = "integration/slot_release_ir.rs"]
mod slot_release_ir;

#[path = "integration/native_ir_inline.rs"]
mod native_ir_inline;

#[path = "integration/lcg_nonneg.rs"]
mod lcg_nonneg;

#[path = "integration/loop_invariant_divisor.rs"]
mod loop_invariant_divisor;

#[path = "integration/nonneg_upper_bound.rs"]
mod nonneg_upper_bound;

#[path = "integration/ptr_index_no_unbacked_inbounds_ir.rs"]
mod ptr_index_no_unbacked_inbounds_ir;
#[path = "integration/signed_index_widening_ir.rs"]
mod signed_index_widening_ir;
#[path = "integration/unchecked_dominance_ir.rs"]
mod unchecked_dominance_ir;

#[path = "integration/unwind_floor_reach.rs"]
mod unwind_floor_reach;

#[path = "integration/thread_local_shared_rc.rs"]
mod thread_local_shared_rc;

#[path = "integration/fast_float_reduction.rs"]
mod fast_float_reduction;

#[path = "integration/float_mode_inline_ir.rs"]
mod float_mode_inline_ir;

#[path = "integration/bounds_redundancy_ir.rs"]
mod bounds_redundancy_ir;

#[path = "integration/relational_bound_ir.rs"]
mod relational_bound_ir;

#[path = "integration/relational_alias_matrix.rs"]
mod relational_alias_matrix;

#[path = "integration/relational_growfactor_ir.rs"]
mod relational_growfactor_ir;

#[path = "integration/relational_accessor_barrier_ir.rs"]
mod relational_accessor_barrier_ir;

#[path = "integration/relational_growcast_ir.rs"]
mod relational_growcast_ir;

#[path = "integration/relational_rebind_ir.rs"]
mod relational_rebind_ir;

#[path = "integration/relational_forupdate_ir.rs"]
mod relational_forupdate_ir;

#[path = "integration/new_array_count_guard_ir.rs"]
mod new_array_count_guard_ir;

#[path = "integration/array_size_guard_site_ir.rs"]
mod array_size_guard_site_ir;

#[path = "integration/return_summary_tail_ir.rs"]
mod return_summary_tail_ir;

#[path = "integration/interproc_fault_ir.rs"]
mod interproc_fault_ir;

#[path = "integration/realloc_idiom_ir.rs"]
mod realloc_idiom_ir;

#[path = "integration/refcount_nullability.rs"]
mod refcount_nullability;

#[path = "integration/nonneg_div_pow2.rs"]
mod nonneg_div_pow2;

#[path = "integration/nonneg_div_zero_guard.rs"]
mod nonneg_div_zero_guard;
#[path = "integration/signed_div_overflow_clause_ir.rs"]
mod signed_div_overflow_clause_ir;

#[path = "integration/nonneg_param_interproc.rs"]
mod nonneg_param_interproc;

#[path = "integration/hir_well_formed.rs"]
mod hir_well_formed;

/// The primitive-method table checked against the stdlib it names: the
/// symbol exists, its return type is the one the table stamps on the call,
/// and its arity leaves room for the receiver.
#[path = "integration/primitive_method_table.rs"]
mod primitive_method_table;

#[path = "integration/stdlib_meta_roundtrip.rs"]
mod stdlib_meta_roundtrip;

#[path = "integration/rmw_single_eval_ir.rs"]
mod rmw_single_eval_ir;

#[path = "integration/ptr_index_ir.rs"]
mod ptr_index_ir;

#[path = "integration/ptr_index_aligned_ir.rs"]
mod ptr_index_aligned_ir;

#[path = "integration/assume_utility_ir.rs"]
mod assume_utility_ir;

#[path = "integration/mul_induction_ir.rs"]
mod mul_induction_ir;

#[path = "integration/owned_string_elems_ir.rs"]
mod owned_string_elems_ir;

#[path = "integration/param_retention_ir.rs"]
mod param_retention_ir;

#[path = "integration/container_acquire_ir.rs"]
mod container_acquire_ir;

#[path = "integration/string_temp_release_ir.rs"]
mod string_temp_release_ir;

#[path = "integration/field_string_reclaim_ir.rs"]
mod field_string_reclaim_ir;

#[path = "integration/trait_producer_reclaim_hir.rs"]
mod trait_producer_reclaim_hir;

#[path = "integration/fused_entries_ir.rs"]
mod fused_entries_ir;

#[path = "integration/byte_buffer_size_ir.rs"]
mod byte_buffer_size_ir;

#[path = "integration/narrowing_cast_nsw_ir.rs"]
mod narrowing_cast_nsw_ir;

#[path = "integration/narrowing_roundtrip_ir.rs"]
mod narrowing_roundtrip_ir;

#[path = "integration/relational_join_ir.rs"]
mod relational_join_ir;

#[path = "integration/mersenne_modulo_ir.rs"]
mod mersenne_modulo_ir;

#[path = "integration/unpredictable_select_ir.rs"]
mod unpredictable_select_ir;

#[path = "integration/arraylist_size_truncation_ir.rs"]
mod arraylist_size_truncation_ir;

#[path = "integration/vector_access_align_ir.rs"]
mod vector_access_align_ir;

#[path = "integration/overaligned_storage_align_ir.rs"]
mod overaligned_storage_align_ir;

#[path = "integration/raw_access_proven_align_ir.rs"]
mod raw_access_proven_align_ir;

#[path = "integration/raw_pointer_access_ir.rs"]
mod raw_pointer_access_ir;

#[path = "integration/rtti_slot_user_instance_ir.rs"]
mod rtti_slot_user_instance_ir;

#[path = "integration/field_load_alignment_ir.rs"]
mod field_load_alignment_ir;

#[path = "integration/thrown_exception_release_ir.rs"]
mod thrown_exception_release_ir;

#[path = "integration/catch_exit_release_ir.rs"]
mod catch_exit_release_ir;

#[path = "integration/struct_alloc_size_ir.rs"]
mod struct_alloc_size_ir;

#[path = "integration/spawn_boxed_result_poll_ir.rs"]
mod spawn_boxed_result_poll_ir;

#[path = "integration/trait_dispatch_poll_ir.rs"]
mod trait_dispatch_poll_ir;

#[path = "integration/exception_poll_coverage_ir.rs"]
mod exception_poll_coverage_ir;
#[path = "integration/inline_attr_ir.rs"]
mod inline_attr_ir;
#[path = "integration/o1_inline_pipeline_ir.rs"]
mod o1_inline_pipeline_ir;
#[path = "integration/purity_branching_body_ir.rs"]
mod purity_branching_body_ir;
#[path = "integration/rect_fill_revectorised_ir.rs"]
mod rect_fill_revectorised_ir;
#[path = "integration/trap_survives_readonly_ir.rs"]
mod trap_survives_readonly_ir;

#[path = "integration/arena_hot_slots_ir.rs"]
mod arena_hot_slots_ir;

#[path = "integration/attribution_ir.rs"]
mod attribution_ir;

#[path = "integration/upsert_idiom_ir.rs"]
mod upsert_idiom_ir;

#[path = "integration/native_malloc_import_keeps_allocator_attrs_ir.rs"]
mod native_malloc_import_keeps_allocator_attrs_ir;

#[path = "integration/unzeroed_alloc_copy_ir.rs"]
mod unzeroed_alloc_copy_ir;

#[path = "integration/unzeroed_alloc_while_fill_ir.rs"]
mod unzeroed_alloc_while_fill_ir;
#[path = "integration/unzeroed_array_ir.rs"]
mod unzeroed_array_ir;

#[path = "integration/shared_alloc_fold_keeps_noalias_ir.rs"]
mod shared_alloc_fold_keeps_noalias_ir;

#[path = "integration/fmt_json.rs"]
mod fmt_json;
#[path = "integration/profile_catch.rs"]
mod profile_catch;
#[path = "integration/profile_deadline.rs"]
mod profile_deadline;
#[path = "integration/profile_features.rs"]
mod profile_features;

#[path = "integration/field_len_ir.rs"]
mod field_len_ir;

#[path = "integration/codegen_unit_equivalence.rs"]
mod codegen_unit_equivalence;

#[path = "integration/incremental_workspace.rs"]
mod incremental_workspace;
#[path = "integration/profiles.rs"]
mod profiles;
#[path = "integration/target_cpu_refusal.rs"]
mod target_cpu_refusal;
#[path = "integration/target_option_help.rs"]
mod target_option_help;

#[path = "integration/root_extern_lib.rs"]
mod root_extern_lib;

#[path = "integration/examples_build.rs"]
mod examples_build;

#[path = "integration/workspace_trait_default.rs"]
mod workspace_trait_default;

#[path = "integration/workspace_generic_path_call.rs"]
mod workspace_generic_path_call;

#[path = "integration/drop_support.rs"]
mod drop_support;

#[path = "integration/drop_order.rs"]
mod drop_order;

#[path = "integration/drop_destructors.rs"]
mod drop_destructors;

#[path = "integration/drop_releases.rs"]
mod drop_releases;

#[path = "integration/drop_shared.rs"]
mod drop_shared;

#[path = "integration/drop_aliases_and_deferred.rs"]
mod drop_aliases_and_deferred;

#[path = "integration/shared_field_handle_release.rs"]
mod shared_field_handle_release;

#[path = "integration/rtti_descendant_set_ir.rs"]
mod rtti_descendant_set_ir;

#[path = "integration/arena_slow_cursor_seed_ir.rs"]
mod arena_slow_cursor_seed_ir;

#[path = "integration/arena_slow_refusal_ir.rs"]
mod arena_slow_refusal_ir;

#[path = "integration/array_header_invariance_ir.rs"]
mod array_header_invariance_ir;

#[path = "integration/hash_seed_invariance_ir.rs"]
mod hash_seed_invariance_ir;

#[path = "integration/exception_message_view_return_ir.rs"]
mod exception_message_view_return_ir;

#[path = "integration/exception_message_view_escape_ir.rs"]
mod exception_message_view_escape_ir;

#[path = "integration/prologue_init_ir.rs"]
mod prologue_init_ir;

#[path = "integration/autovec_bounds_precheck_ir.rs"]
mod autovec_bounds_precheck_ir;

#[path = "integration/autovec_interleaved_ir.rs"]
mod autovec_interleaved_ir;

#[path = "integration/autovec_lane_operators_ir.rs"]
mod autovec_lane_operators_ir;
#[path = "integration/vector_reduce_label_ir.rs"]
mod vector_reduce_label_ir;

#[path = "integration/coro_frame_drop_hir.rs"]
mod coro_frame_drop_hir;

#[path = "integration/handle_release_hir.rs"]
mod handle_release_hir;

#[path = "integration/literal_buffer_unwind.rs"]
mod literal_buffer_unwind;

#[path = "integration/harness_is_wired.rs"]
mod harness_is_wired;

#[path = "integration/launch_door_ir.rs"]
mod launch_door_ir;

#[path = "integration/arena_handover_ir.rs"]
mod arena_handover_ir;

#[path = "integration/launch_result_ir.rs"]
mod launch_result_ir;

#[path = "integration/launch_argument_ir.rs"]
mod launch_argument_ir;

#[path = "integration/runtime_decl_ir.rs"]
mod runtime_decl_ir;

#[path = "integration/alloc_family_ir.rs"]
mod alloc_family_ir;

#[path = "integration/frame_buffer_ir.rs"]
mod frame_buffer_ir;

#[path = "integration/refcount_string_family_ir.rs"]
mod refcount_string_family_ir;

#[path = "integration/exception_family_ir.rs"]
mod exception_family_ir;

#[path = "integration/arena_bounds_family_ir.rs"]
mod arena_bounds_family_ir;

#[path = "integration/arena_array_ir.rs"]
mod arena_array_ir;

#[path = "integration/arena_spliced_children_ir.rs"]
mod arena_spliced_children_ir;

#[path = "integration/runtime_attrs_ir.rs"]
mod runtime_attrs_ir;

#[path = "integration/runtime_leaf_memory_attrs_ir.rs"]
mod runtime_leaf_memory_attrs_ir;

#[path = "integration/bench_ir_floor.rs"]
mod bench_ir_floor;

#[path = "integration/bench_check_inventory.rs"]
mod bench_check_inventory;

#[path = "integration/array_element_range_ir.rs"]
mod array_element_range_ir;

#[path = "integration/modular_table_rem_ir.rs"]
mod modular_table_rem_ir;

#[path = "integration/coalesce_accessor_ir.rs"]
mod coalesce_accessor_ir;

#[path = "integration/coalesce_nonneg_index_ir.rs"]
mod coalesce_nonneg_index_ir;

#[path = "integration/fault_carried_guard_ir.rs"]
mod fault_carried_guard_ir;

#[path = "integration/loaded_pointer_align_ir.rs"]
mod loaded_pointer_align_ir;

#[path = "integration/arraylist_set_fault_elision_ir.rs"]
mod arraylist_set_fault_elision_ir;

#[path = "integration/relational_counter_step_ir.rs"]
mod relational_counter_step_ir;

#[path = "integration/relational_literal_reset_ir.rs"]
mod relational_literal_reset_ir;

#[path = "integration/relational_static_field_length_ir.rs"]
mod relational_static_field_length_ir;

#[path = "integration/relational_entry_floor_ir.rs"]
mod relational_entry_floor_ir;

#[path = "integration/simd_capabilities_from_target_ir.rs"]
mod simd_capabilities_from_target_ir;

#[path = "integration/relational_access_bounds_following_ir.rs"]
mod relational_access_bounds_following_ir;

#[path = "integration/relational_entry_sealed_ir.rs"]
mod relational_entry_sealed_ir;

#[path = "integration/relational_unsat_state_is_bottom_ir.rs"]
mod relational_unsat_state_is_bottom_ir;

#[path = "integration/unsigned_arg_range_assume_ir.rs"]
mod unsigned_arg_range_assume_ir;

#[path = "integration/ir_counts.rs"]
mod ir_counts;

#[path = "integration/ir_floor_table.rs"]
mod ir_floor_table;

#[path = "integration/string_builder_grow_ir.rs"]
mod string_builder_grow_ir;

#[path = "integration/short_trip_vectorize_ir.rs"]
mod short_trip_vectorize_ir;

#[path = "integration/fma_inline_on_fma_target_ir.rs"]
mod fma_inline_on_fma_target_ir;

#[path = "integration/payload_binder_move_ir.rs"]
mod payload_binder_move_ir;

#[path = "integration/never_returning_call_ir.rs"]
mod never_returning_call_ir;

#[path = "integration/arena_matrix_support.rs"]
mod arena_matrix_support;

#[path = "integration/arena_matrix.rs"]
mod arena_matrix;

#[path = "integration/arena_matrix_array_scopes.rs"]
mod arena_matrix_array_scopes;

#[path = "integration/arena_matrix_array_faults.rs"]
mod arena_matrix_array_faults;

#[path = "integration/arena_matrix_array_controls.rs"]
mod arena_matrix_array_controls;

#[path = "integration/arena_matrix_array_frames.rs"]
mod arena_matrix_array_frames;

#[path = "integration/arena_matrix_finalizers.rs"]
mod arena_matrix_finalizers;

#[path = "integration/arena_matrix_objects.rs"]
mod arena_matrix_objects;

#[path = "integration/arena_matrix_object_chains.rs"]
mod arena_matrix_object_chains;

#[path = "integration/tier_matrix_support.rs"]
mod tier_matrix_support;

#[path = "integration/tier_matrix_stack.rs"]
mod tier_matrix_stack;

#[path = "integration/tier_matrix_heap.rs"]
mod tier_matrix_heap;

#[path = "integration/tier_matrix_huge.rs"]
mod tier_matrix_huge;

#[path = "integration/tier_matrix_shared.rs"]
mod tier_matrix_shared;

#[path = "integration/tier_matrix_arrays.rs"]
mod tier_matrix_arrays;

#[path = "integration/tier_matrix_unwind.rs"]
mod tier_matrix_unwind;

#[path = "integration/exit_value_ir.rs"]
mod exit_value_ir;

#[path = "integration/owned_graph_matrix.rs"]
mod owned_graph_matrix;

#[path = "integration/field_reclaim_matrix.rs"]
mod field_reclaim_matrix;

#[path = "integration/launch_ownership_matrix.rs"]
mod launch_ownership_matrix;

#[path = "integration/array_part_owners.rs"]
mod array_part_owners;
#[path = "integration/field_slot_departures.rs"]
mod field_slot_departures;
#[path = "integration/flagged_owner_reads.rs"]
mod flagged_owner_reads;
#[path = "integration/local_generation_matrix.rs"]
mod local_generation_matrix;
#[path = "integration/replaced_owner_reads.rs"]
mod replaced_owner_reads;
#[path = "integration/replaced_slot_reads.rs"]
mod replaced_slot_reads;
#[path = "integration/stored_over_a_mut_parameter.rs"]
mod stored_over_a_mut_parameter;

#[path = "integration/branch_owner_matrix.rs"]
mod branch_owner_matrix;

#[path = "integration/chosen_value_matrix.rs"]
mod chosen_value_matrix;
#[path = "integration/loop_turns/mod.rs"]
mod loop_turns;
#[path = "integration/ownership_journeys/mod.rs"]
mod ownership_journeys;

#[path = "integration/borrowed_param_store_matrix.rs"]
mod borrowed_param_store_matrix;

#[path = "integration/soundness_matrix_support.rs"]
mod soundness_matrix_support;

#[path = "integration/soundness_matrix_objects.rs"]
mod soundness_matrix_objects;

#[path = "integration/soundness_matrix_arrays.rs"]
mod soundness_matrix_arrays;

#[path = "integration/soundness_matrix_exceptions.rs"]
mod soundness_matrix_exceptions;

#[path = "integration/soundness_matrix_loops.rs"]
mod soundness_matrix_loops;

#[path = "integration/soundness_matrix_shared.rs"]
mod soundness_matrix_shared;

#[path = "integration/soundness_matrix_concurrency.rs"]
mod soundness_matrix_concurrency;

#[path = "integration/soundness_matrix_shapes.rs"]
mod soundness_matrix_shapes;

#[path = "integration/arena_coverage_ir.rs"]
mod arena_coverage_ir;

#[path = "integration/arena_coverage_controls_ir.rs"]
mod arena_coverage_controls_ir;

#[path = "integration/soundness_matrix_buffers.rs"]
mod soundness_matrix_buffers;

#[path = "integration/loop_arena_array_ir.rs"]
mod loop_arena_array_ir;

#[path = "integration/enum_payload_matrix.rs"]
mod enum_payload_matrix;

#[path = "integration/param_readonly_struct_ir.rs"]
mod param_readonly_struct_ir;
