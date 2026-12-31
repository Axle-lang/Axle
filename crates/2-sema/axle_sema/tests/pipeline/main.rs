//! Integration tests for the sema pipeline: each compiles a source through
//! the public API and reads the program or the diagnostics that come back.
//!
//! Split by theme:
//! - [`core`] — happy paths + localized error paths across inference,
//!   type-checking, binary ops, scopes, calls, return types, control
//!   flow, mutability, declarations, globals, variadics, strings,
//!   arrays, nested declarations, imports, error messages.
//! - [`error_cases`] — "intentional error" programs where the assertion
//!   is `result.is_err()`. Reading this file tells you what sema
//!   actively rejects.
//! - [`invariants`] — structural invariants on the typed program
//!   (every lowered expression carries a resolved type, span collisions
//!   don't leak, …).

pub(crate) use axle_sema_core::error;
pub(crate) use axle_sema_testkit::*;

mod accessor_coalesce;
mod arena_placement;
mod arena_spliced_children;
mod array_literal_element_width;
mod auto_vectorize_const_global_bound;
mod auto_vectorize_counted_while;
mod autovec_compound_store;
mod autovec_declared_buffer_guard;
mod autovec_exact_span;
mod autovec_journal;
mod autovec_logical_select;
mod autovec_named_mask;
mod bound_locals;
mod bounded_divisor;
mod bounds_hoist_adversarial;
mod call_grants;
mod cast_range;
mod core;
mod departing_release;
mod derived_constructor_zero_fill;
mod drop_clears_the_field;
mod drop_places;
mod drop_refusals;
mod entry_array_param_count;
mod enum_payload_coercion;
mod enum_teardown;
mod error_cases;
mod escape_stamp;
mod for_of_iteration;
mod frame_form_journal;
mod generic_application;
mod global_const_folding;
mod guard_narrowing;
mod hir_dump;
mod implicit_float_to_int;
mod int_literal_ranges;
mod invariants;
mod launched_shared_atomicity;
mod local_generation;
mod local_nullability;
mod loop_hoist_displaced;
mod loop_hoist_purity;
mod loop_shapes;
mod match_scrutinee_release;
mod method_return_summary;
mod name_refusals;
mod nesting_limits;
mod never_returning_call;
mod null_into_tagged_slot;
mod nullable_owner_release;
mod nullable_return_lift;
mod object_sharing;
mod ownership_soundness_refusals;
mod ownership_verbs;
mod owning_tuples;
mod param_alias_release;
mod pipeline_gating;
mod purity_branching;
mod reach;
mod reach_dependencies;
mod relational_array_param_len;
mod relational_class_invariant_stamp;
mod relational_consume;
mod relational_positivity_callers;
mod relational_restated_guard;
mod relational_unsat_state;
mod release_journal;
mod release_pairing;
mod release_shapes_soundness;
mod release_termination;
mod returned_literal_counts;
mod same_frame_try_release;
mod short_trip_loops;
mod site_constructor;
mod slot_widening;
mod stdlib_factory_release;
mod store_consume;
mod store_verdicts;
mod strict_errors;
mod string_concat_fresh;
mod super_call_self_attrs;
mod synchronized_operand;
mod tail_release_order;
mod task_handle_argument;
mod tier_decisions_arrays;
mod tier_decisions_objects;
mod tier_journal;
mod tier_probe;
mod tier_twisted;
mod trip_count_additive_while;
mod unsafe_block_scope;
mod value_gestures;
mod void_position;
mod waiting_argument_release;
mod workspace;
mod workspace_traits;
