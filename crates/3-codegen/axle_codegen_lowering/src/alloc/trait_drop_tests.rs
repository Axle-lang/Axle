//! Unit tests of the `trait_drop` module.

use axle_common::abi::{rtti, symbol};
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, CallConvention, HirFunctionKind, TraitReleaseBody,
};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;

use crate::error::msg;
use crate::labels;
use crate::test_support::{block_text, compile_errors, function_body, position_of};
use crate::{compile_hir_to_module, compile_hir_to_module_with_meta_and_opts, CodegenOptions};

/// Name of the function every fixture releases from.
const RELEASE: &str = "release_dyn";
/// Name of the per-trait shared release function the fixtures register.
const SHARED_DESTROY: &str = "trait_destroy";
/// The destructor's name as the module spells it.
const DTOR: &str = "Cell::__dtor";
/// The implementer with a destructor, as the module names it.
const CELL: &str = "Cell";
/// The implementer without one.
const PLAIN: &str = "Plain";
/// How many classes implement the fixture trait.
const IMPLEMENTERS: usize = 2;

fn sp() -> Span {
    Span::dummy()
}

/// Compiles `hir` and answers the module's IR text, after verifying it.
fn module_ir(hir: &HirProgram) -> String {
    let ctx = Context::new();
    let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    module.ir_text()
}

/// How many lines of `text` hold `needle`.
fn lines_holding(text: &str, needle: &str) -> usize {
    text.lines().filter(|line| line.contains(needle)).count()
}

fn raw_pointer() -> HirType {
    HirType::Ptr(None)
}

fn add_class(hir: &mut HirProgram, name: &str) -> TypeId {
    hir.add_type(HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields: vec![HirField {
            name: "n".into(),
            ty: HirType::I32,
            span: sp(),
            visibility: Visibility::Public,
        }],
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

/// `Cell::__dtor(self)`.
fn cell_destructor(cell: TypeId) -> HirFunction {
    HirFunction {
        name: DTOR.into(),
        kind: HirFunctionKind::Destructor {
            class: cell,
            self_param: ParamId::new(0),
        },
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: raw_pointer(),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![], sp()),
        span: sp(),
        ..Default::default()
    }
}

fn param_expr(ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        sp(),
        ty,
        HirExprKind::Param(ParamId::new(0)),
    )
}

/// `fn name(p : ptr) { drop_trait_object p }`.
fn trait_release_function(name: &str, shape: TypeId, nullable: bool) -> HirFunction {
    HirFunction {
        name: name.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: raw_pointer(),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::DropTraitObject {
                    trait_id: shape,
                    ptr: param_expr(raw_pointer()),
                    nullable,
                },
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    }
}

/// The fixture trait with its implementers, before any release is added.
struct ShapeProgram {
    hir: HirProgram,
    shape: TypeId,
    cell: TypeId,
}

/// Trait `Shape` implemented by `Cell` (which has a destructor) and `Plain`
/// (which has none); with `with_shared_destroy`, also the per-trait shared
/// release function sema synthesizes.
fn shape_program(with_shared_destroy: bool) -> ShapeProgram {
    let mut hir = HirProgram::new();
    let shape = hir.add_type(HirTypeDef::Trait {
        name: "Shape".into(),
        type_params: vec![],
        methods: vec![],
        extends: vec![],
        span: sp(),
    });
    let cell = add_class(&mut hir, CELL);
    let plain = add_class(&mut hir, PLAIN);
    hir.push_function(cell_destructor(cell));
    hir.trait_impl_closure.insert(shape, vec![cell, plain]);
    if with_shared_destroy {
        // Stamped as sema's `call_convention` stamps an internal free function.
        let mut shared = trait_release_function(SHARED_DESTROY, shape, true);
        shared.set_call_convention(CallConvention::Fast);
        shared.set_trait_release_body(TraitReleaseBody::Dispatcher);
        let destroy = hir.push_function(shared);
        hir.trait_destroy_fns.insert(shape, destroy);
    }
    ShapeProgram { hir, shape, cell }
}

/// The IR of the program whose only release is the inline, non-null
/// `release_dyn`.
fn inline_release_ir() -> String {
    let ShapeProgram { mut hir, shape, .. } = shape_program(false);
    hir.push_function(trait_release_function(RELEASE, shape, false));
    module_ir(&hir)
}

/// `fn release_dyn(a : own Cell[]) { free_array a, per-slot trait release }`.
fn element_walk_program(with_shared_destroy: bool) -> HirProgram {
    let ShapeProgram {
        mut hir,
        shape,
        cell,
    } = shape_program(with_shared_destroy);
    let array_ty = HirType::Array {
        elem: Box::new(HirType::HeapOwned(Box::new(HirType::User(cell)))),
        size: ArraySize::Dynamic,
    };
    hir.push_function(HirFunction {
        name: RELEASE.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "a".into(),
            ty: array_ty.clone(),
            ..Default::default()
        }],
        return_type: HirType::Unit,
        body: HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::FreeArray {
                    ptr: param_expr(array_ty),
                    element_cleanup: ArrayElementCleanup::TraitObject(shape),
                },
                sp(),
            )],
            sp(),
        ),
        span: sp(),
        ..Default::default()
    });
    hir
}

/// The tag is the object's leading word: read straight off the pointer, no
/// field offset in between, because every trait-typed receiver is a header
/// class.
#[test]
fn test_emit_dispatch_reads_the_tag_from_the_start_of_the_object() {
    let body = function_body(&inline_release_ir(), RELEASE);
    let tag_load = body
        .lines()
        .find(|line| line.contains(&format!("%{} = load i32", labels::LL_TRAIT_DROP_TAG_LOAD)))
        .unwrap_or_else(|| panic!("the tag is loaded as a 32-bit word — body:\n{body}"));
    let before_switch = &body[..position_of(&body, "switch")];
    assert!(
        !before_switch.contains("getelementptr"),
        "the tag read must not offset the pointer — line: {tag_load}\nbody:\n{body}"
    );
}

/// One arm per implementer of the trait's closure: a missing arm would send
/// a live class to the abort.
#[test]
fn test_emit_dispatch_switch_has_one_case_per_implementer() {
    let body = function_body(&inline_release_ir(), RELEASE);
    let cases = lines_holding(&body, &format!("label %{}", labels::LL_TRAIT_DROP_CASE));
    assert_eq!(
        cases, IMPLEMENTERS,
        "one case per implementer — body:\n{body}"
    );
}

/// Each case is keyed by the runtime tag its class stamped on allocation.
#[test]
fn test_emit_dispatch_cases_are_keyed_by_the_implementers_rtti_tags() {
    let body = function_body(&inline_release_ir(), RELEASE);
    for class in [CELL, PLAIN] {
        let tag = rtti::tag_for_name(class) as i32;
        let case = format!("i32 {tag}, label %{}", labels::LL_TRAIT_DROP_CASE);
        assert!(
            body.contains(&case),
            "`{class}` is dispatched on its name-keyed tag — body:\n{body}"
        );
    }
}

/// Only the class that has a destructor runs one; every arm frees.
#[test]
fn test_emit_dispatch_runs_a_destructor_only_for_classes_that_have_one() {
    let body = function_body(&inline_release_ir(), RELEASE);
    let destructor_calls = body
        .lines()
        .filter(|line| line.contains("call") && line.contains(DTOR))
        .count();
    assert_eq!(
        destructor_calls, 1,
        "only `Cell` has a destructor — body:\n{body}"
    );
    let frees = lines_holding(&body, &format!("@{}(", symbol::FREE));
    assert_eq!(
        frees, IMPLEMENTERS,
        "every arm releases its object — body:\n{body}"
    );
}

/// Within an arm, the destructor sees the object before it is freed.
#[test]
fn test_emit_dispatch_arm_runs_the_destructor_before_the_free() {
    let body = function_body(&inline_release_ir(), RELEASE);
    // The arm is found by what it calls: its label carries the arm's rank.
    let arm = body
        .split(
            "

",
        )
        .find(|block| block.contains(DTOR))
        .expect("one arm runs the destructor");
    let destructor_at = position_of(arm, DTOR);
    let free_at = position_of(arm, &format!("@{}(", symbol::FREE));
    assert!(
        destructor_at < free_at,
        "the destructor precedes the free — arm:\n{arm}"
    );
}

/// The release is per arm: the merge block only continues, so no path frees
/// twice and none frees an object an arm already released.
#[test]
fn test_emit_dispatch_merge_block_releases_nothing() {
    let body = function_body(&inline_release_ir(), RELEASE);
    let merge = block_text(&body, labels::LL_TRAIT_DROP_MERGE);
    assert!(
        !merge.contains(&format!("@{}(", symbol::FREE)),
        "the merge must not free again — merge block:\n{merge}"
    );
}

/// A tag outside the closure aborts with the drift diagnostic instead of
/// falling into undefined control flow.
#[test]
fn test_emit_dispatch_default_arm_aborts_with_the_drift_message() {
    let ir = inline_release_ir();
    let body = function_body(&ir, RELEASE);
    let default = block_text(&body, labels::LL_TRAIT_DROP_DEFAULT);
    assert!(
        default.contains(&format!("@{}(", symbol::PANIC_MSG)),
        "the default arm aborts with a message — default block:\n{default}"
    );
    assert!(
        default.contains("unreachable"),
        "the abort does not return — default block:\n{default}"
    );
    assert!(
        ir.contains(msg::TRAIT_DROP_NO_MATCH_PANIC),
        "the abort names the closure drift — IR:\n{ir}"
    );
}

/// A trait-typed value cannot exist without a declarer, so an empty closure is
/// a refusal naming the drift, not an empty `switch`.
#[test]
fn test_emit_dispatch_trait_without_implementers_is_refused_with_a_typed_error() {
    let ShapeProgram { mut hir, shape, .. } = shape_program(false);
    hir.trait_impl_closure.remove(&shape);
    hir.push_function(trait_release_function(RELEASE, shape, false));
    let errors = compile_errors(&hir);
    assert!(
        errors
            .iter()
            .any(|e| e.to_string().contains(msg::TRAIT_DROP_NO_IMPLEMENTORS)),
        "got: {errors:?}"
    );
}

/// The shared function's call site carries the callee's calling convention;
/// a mismatch is undefined behaviour LLVM resolves by dropping the call.
#[test]
fn test_release_through_the_shared_function_keeps_its_calling_convention() {
    let ShapeProgram { mut hir, shape, .. } = shape_program(true);
    hir.push_function(trait_release_function(RELEASE, shape, false));
    let ctx = Context::new();
    let options = CodegenOptions {
        internal_linkage_default: true,
        ..Default::default()
    };
    let module = compile_hir_to_module_with_meta_and_opts(
        &hir,
        &ctx,
        "t",
        &StdlibMetadata::with_defaults(),
        options,
    )
    .expect("the program compiles");
    module.verify().expect("the emitted IR verifies");
    let ir = module.ir_text();
    let callee = format!("@{SHARED_DESTROY}(");
    let definition = ir
        .lines()
        .find(|line| line.starts_with("define ") && line.contains(&callee))
        .unwrap_or_else(|| panic!("the shared function is defined — IR:\n{ir}"));
    assert!(
        definition.contains("fastcc"),
        "an internal free function is fastcc — line: {definition}"
    );
    let caller = function_body(&ir, RELEASE);
    let call = caller
        .lines()
        .find(|line| line.contains(&callee))
        .unwrap_or_else(|| panic!("the release calls it — body:\n{caller}"));
    assert!(
        call.contains("fastcc"),
        "the call site states the callee's convention — line: {call}"
    );
}

/// With the shared function present, a site is one call and no dispatch.
#[test]
fn test_release_through_the_shared_function_emits_no_inline_dispatch() {
    let ShapeProgram { mut hir, shape, .. } = shape_program(true);
    hir.push_function(trait_release_function(RELEASE, shape, false));
    let body = function_body(&module_ir(&hir), RELEASE);
    assert!(
        body.contains(&format!("@{SHARED_DESTROY}(")),
        "the release calls the shared function — body:\n{body}"
    );
    assert!(
        !body.contains("switch") && !body.contains(labels::LL_TRAIT_DROP_TAG_LOAD),
        "the dispatch lives only in the shared function — body:\n{body}"
    );
}

/// An array walk already skipped a null slot, so the per-slot release adds
/// no null test of its own: exactly one guard per slot.
#[test]
fn test_release_in_an_element_walk_dispatches_without_a_second_null_test() {
    let body = function_body(&module_ir(&element_walk_program(false)), RELEASE);
    assert!(
        body.contains(labels::LL_ARR_FREE_IS_NULL),
        "the walk tests each slot against null — body:\n{body}"
    );
    assert!(
        body.contains("switch"),
        "each slot is dispatched on its tag — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_TRAIT_DROP_IS_NULL),
        "the slot is already known non-null — body:\n{body}"
    );
}

/// With the shared function present, the walk calls it for each slot.
#[test]
fn test_release_in_an_element_walk_calls_the_shared_function_per_slot() {
    let body = function_body(&module_ir(&element_walk_program(true)), RELEASE);
    let slot_body = block_text(&body, labels::LL_ARR_FREE_CLEANUP_BB);
    assert!(
        slot_body.contains(&format!("@{SHARED_DESTROY}(")),
        "each non-null slot is released by the shared function — slot block:\n{slot_body}"
    );
    assert!(
        !body.contains("switch"),
        "the walk repeats no dispatch — body:\n{body}"
    );
}
