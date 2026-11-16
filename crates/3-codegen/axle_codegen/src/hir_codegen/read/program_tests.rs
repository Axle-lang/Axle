//! Unit tests of the `program` module.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{GlobalId, HirConstValue, HirProgram, HirType, POS_INF};

use axle_codegen_kernel::ir::Context;

use super::*;
use crate::hir_codegen::CodegenOptions;

/// The node id the stamp tables are keyed by in these tests.
const NODE: u32 = 7;
/// A node id no table carries.
const OTHER_NODE: u32 = 8;
/// An upper bound the interval tests prove.
const CEILING: i128 = 100;
/// The value the global fixture is initialised with.
const GLOBAL_VALUE: i128 = 42;

fn node() -> HirNodeId {
    HirNodeId::new(NODE)
}

fn codegen<'ctx, 'hir>(
    context: &'ctx Context,
    hir: &'hir HirProgram,
) -> ProgramCodegen<'ctx, 'hir> {
    ProgramCodegen::new_with_opts(
        context,
        "program_read_test",
        StdlibMetadata::empty(),
        hir,
        CodegenOptions::default(),
    )
    .expect("ProgramCodegen::new_with_opts must succeed for a hand-built program")
}

/// A program whose `nonneg_values` holds `interval` for [`node`].
fn hir_with_interval(interval: Interval) -> HirProgram {
    let mut hir = HirProgram::new();
    hir.set_nonneg_values(HashMap::from([(node(), interval)]));
    hir
}

/// The four prologue flags answer false on a program no pass touched, so a
/// plain program pays for none of them.
#[test]
fn test_prologue_flags_of_an_untouched_program_are_all_off() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen(&context, &hir);

    assert!(!needs_simd_init(&cg));
    assert!(!needs_class_registry(&cg));
    assert!(!needs_hash_seed(&cg));
    assert!(!needs_arena_ops(&cg));
}

/// Each flag reads its own stamp: setting one leaves the other three off.
#[test]
fn test_needs_simd_init_reads_only_the_simd_stamp() {
    let mut hir = HirProgram::new();
    hir.uses_simd = true;
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(needs_simd_init(&cg));
    assert!(!needs_class_registry(&cg));
    assert!(!needs_hash_seed(&cg));
    assert!(!needs_arena_ops(&cg));
}

#[test]
fn test_needs_class_registry_reads_only_the_exceptions_stamp() {
    let mut hir = HirProgram::new();
    hir.record_uses_exceptions();
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(needs_class_registry(&cg));
    assert!(!needs_simd_init(&cg));
    assert!(!needs_hash_seed(&cg));
    assert!(!needs_arena_ops(&cg));
}

#[test]
fn test_needs_hash_seed_reads_only_the_hash_key_stamp() {
    let mut hir = HirProgram::new();
    hir.uses_hash_key = true;
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(needs_hash_seed(&cg));
    assert!(!needs_simd_init(&cg));
    assert!(!needs_class_registry(&cg));
    assert!(!needs_arena_ops(&cg));
}

#[test]
fn test_needs_arena_ops_reads_only_the_arena_stamp() {
    let mut hir = HirProgram::new();
    hir.set_uses_arena(true);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(needs_arena_ops(&cg));
    assert!(!needs_simd_init(&cg));
    assert!(!needs_class_registry(&cg));
    assert!(!needs_hash_seed(&cg));
}

/// A missing stamp costs a layout hint: the answer is "neither arm".
#[test]
fn test_cold_if_arm_without_a_stamp_is_neither() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen(&context, &hir);

    assert_eq!(cold_if_arm(&cg, node()), ColdArm::Neither);
}

#[test]
fn test_cold_if_arm_reads_the_stamp_of_its_own_condition() {
    let mut hir = HirProgram::new();
    hir.cold_if_arms.insert(node(), ColdArm::Then);
    hir.cold_if_arms
        .insert(HirNodeId::new(OTHER_NODE), ColdArm::Else);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(cold_if_arm(&cg, node()), ColdArm::Then);
    assert_eq!(cold_if_arm(&cg, HirNodeId::new(OTHER_NODE)), ColdArm::Else);
}

#[test]
fn test_branch_predictability_without_a_stamp_is_unknown() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        branch_predictability(&cg, node()),
        BranchPredictability::Unknown
    );
}

#[test]
fn test_branch_predictability_reads_the_stamp_of_its_own_condition() {
    let mut hir = HirProgram::new();
    hir.set_unpredictable_branches(HashSet::from([node()]));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        branch_predictability(&cg, node()),
        BranchPredictability::Unpredictable
    );
    assert_eq!(
        branch_predictability(&cg, HirNodeId::new(OTHER_NODE)),
        BranchPredictability::Unknown
    );
}

/// No entry proves nothing, so the checked-arithmetic guard stays.
#[test]
fn test_proven_count_ceiling_without_an_entry_is_none() {
    let context = Context::new();
    let hir = HirProgram::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), None);
}

#[test]
fn test_proven_count_ceiling_is_the_upper_end_of_a_nonnegative_range() {
    let hir = hir_with_interval(Interval::Range { lo: 0, hi: CEILING });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), Some(CEILING as u64));
}

/// A zero count has a ceiling of zero: the range is bounded, not absent.
#[test]
fn test_proven_count_ceiling_of_the_constant_zero_is_some_zero() {
    let hir = hir_with_interval(Interval::constant(0));
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), Some(0));
}

/// The multiply reads its operand unsigned: a negative floor makes the
/// ceiling say nothing about the value it sees.
#[test]
fn test_proven_count_ceiling_with_a_negative_floor_is_none() {
    let hir = hir_with_interval(Interval::Range {
        lo: -1,
        hi: CEILING,
    });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), None);
}

/// `⊥` says the node is unreachable, which is a claim about no value and
/// not a ceiling.
#[test]
fn test_proven_count_ceiling_of_the_empty_interval_is_none() {
    let hir = hir_with_interval(Interval::Empty);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), None);
}

/// An unbounded upper end is no finite ceiling.
#[test]
fn test_proven_count_ceiling_of_an_unbounded_range_is_none() {
    let hir = hir_with_interval(Interval::Range { lo: 0, hi: POS_INF });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, node()), None);
}

/// The largest `u64` is still a ceiling; one past it is not representable
/// and keeps the guard.
#[test]
fn test_proven_count_ceiling_is_exact_at_the_u64_boundary() {
    let at_limit = hir_with_interval(Interval::Range {
        lo: 0,
        hi: i128::from(u64::MAX),
    });
    let past_limit = hir_with_interval(Interval::Range {
        lo: 0,
        hi: i128::from(u64::MAX) + 1,
    });
    let context = Context::new();
    let at_limit_cg = codegen(&context, &at_limit);
    let past_limit_cg = codegen(&context, &past_limit);

    assert_eq!(proven_count_ceiling(&at_limit_cg, node()), Some(u64::MAX));
    assert_eq!(proven_count_ceiling(&past_limit_cg, node()), None);
}

/// The ceiling is read for the node it is keyed by, not for its neighbours.
#[test]
fn test_proven_count_ceiling_of_another_node_is_none() {
    let hir = hir_with_interval(Interval::Range { lo: 0, hi: CEILING });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(proven_count_ceiling(&cg, HirNodeId::new(OTHER_NODE)), None);
}

#[test]
fn test_count_is_nonneg_when_the_floor_is_zero_or_above() {
    let zero = hir_with_interval(Interval::Range { lo: 0, hi: CEILING });
    let positive = hir_with_interval(Interval::Range { lo: 1, hi: CEILING });
    let context = Context::new();
    let zero_cg = codegen(&context, &zero);
    let positive_cg = codegen(&context, &positive);

    assert!(count_is_nonneg(&zero_cg, node()));
    assert!(count_is_nonneg(&positive_cg, node()));
}

#[test]
fn test_count_is_nonneg_is_false_for_a_negative_floor() {
    let hir = hir_with_interval(Interval::Range {
        lo: -1,
        hi: CEILING,
    });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(!count_is_nonneg(&cg, node()));
}

/// Absent (nothing proven) and `⊥` (unreachable) are both "not proven
/// non-negative": the sign guard stays.
#[test]
fn test_count_is_nonneg_is_false_without_an_entry_and_for_the_empty_interval() {
    let empty = hir_with_interval(Interval::Empty);
    let absent = HirProgram::new();
    let context = Context::new();
    let empty_cg = codegen(&context, &empty);
    let absent_cg = codegen(&context, &absent);

    assert!(!count_is_nonneg(&empty_cg, node()));
    assert!(!count_is_nonneg(&absent_cg, node()));
}

/// The floor and the ceiling are separate questions: a count can be proven
/// non-negative with no finite ceiling, and the two guards must not both
/// fall on that one answer.
#[test]
fn test_count_is_nonneg_does_not_imply_a_ceiling() {
    let hir = hir_with_interval(Interval::Range { lo: 0, hi: POS_INF });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(count_is_nonneg(&cg, node()));
    assert_eq!(proven_count_ceiling(&cg, node()), None);
}

#[test]
fn test_interned_string_returns_the_string_behind_the_id() {
    let mut hir = HirProgram::new();
    let first = hir.intern_string("alpha".to_string());
    let second = hir.intern_string("beta".to_string());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(interned_string(&cg, first.0), Some("alpha"));
    assert_eq!(interned_string(&cg, second.0), Some("beta"));
}

/// An id the program does not carry is `None`, including the first id past
/// the table and the largest id.
#[test]
fn test_interned_string_of_an_out_of_range_id_is_none() {
    let mut hir = HirProgram::new();
    let only = hir.intern_string("alpha".to_string());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(interned_string(&cg, only.0 + 1), None);
    assert_eq!(interned_string(&cg, u32::MAX), None);
}

#[test]
fn test_global_const_returns_the_definition_with_its_stamped_value() {
    let mut hir = HirProgram::new();
    let id = hir.push_global(HirGlobal {
        id: GlobalId::new(0),
        name: "LIMIT".to_string(),
        ty: HirType::I32,
        init: HirConstValue::Int(GLOBAL_VALUE),
        span: Span::dummy(),
    });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    let global = global_const(&cg, id.0).expect("the pushed global is addressable");

    assert_eq!(global.name, "LIMIT");
    assert!(matches!(global.init, HirConstValue::Int(value) if value == GLOBAL_VALUE));
}

#[test]
fn test_global_const_of_an_out_of_range_id_is_none() {
    let mut hir = HirProgram::new();
    let id = hir.push_global(HirGlobal {
        id: GlobalId::new(0),
        name: "LIMIT".to_string(),
        ty: HirType::I32,
        init: HirConstValue::Int(GLOBAL_VALUE),
        span: Span::dummy(),
    });
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert!(global_const(&cg, id.0 + 1).is_none());
    assert!(global_const(&cg, u32::MAX).is_none());
}
