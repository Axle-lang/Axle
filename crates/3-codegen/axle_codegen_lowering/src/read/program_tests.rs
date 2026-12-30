//! Unit tests of the `program` module.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{GlobalId, StringId};
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirConstValue, HirProgram};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use super::*;
use crate::CodegenOptions;

/// The node id the stamp tables are keyed by in these tests.
const NODE: HirNodeId = HirNodeId::new(7);
/// A node id no table carries.
const OTHER_NODE: HirNodeId = HirNodeId::new(8);
/// The value the global fixture is initialised with.
const GLOBAL_VALUE: i128 = 42;

fn node() -> HirNodeId {
    NODE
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
    hir.cold_if_arms.insert(OTHER_NODE, ColdArm::Else);
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(cold_if_arm(&cg, node()), ColdArm::Then);
    assert_eq!(cold_if_arm(&cg, OTHER_NODE), ColdArm::Else);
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
        branch_predictability(&cg, OTHER_NODE),
        BranchPredictability::Unknown
    );
}

#[test]
fn test_interned_string_returns_the_string_behind_the_id() {
    let mut hir = HirProgram::new();
    let first = hir.intern_string("alpha".to_string());
    let second = hir.intern_string("beta".to_string());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(interned_string(&cg, first), Some("alpha"));
    assert_eq!(interned_string(&cg, second), Some("beta"));
}

/// An id the program does not carry is `None`, including the first id past
/// the table and the largest id.
#[test]
fn test_interned_string_of_an_out_of_range_id_is_none() {
    let mut hir = HirProgram::new();
    let only = hir.intern_string("alpha".to_string());
    let context = Context::new();
    let cg = codegen(&context, &hir);

    assert_eq!(
        interned_string(&cg, StringId::new(u32::from(only) + 1)),
        None
    );
    assert_eq!(interned_string(&cg, StringId::new(u32::MAX)), None);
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

    let global = global_const(&cg, id).expect("the pushed global is addressable");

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

    assert!(global_const(&cg, GlobalId::new(u32::from(id) + 1)).is_none());
    assert!(global_const(&cg, GlobalId::new(u32::MAX)).is_none());
}
