//! Unit tests of the `free` module.

use std::collections::HashSet;

use axle_common::abi::symbol;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{HirFunctionKind, TraitReleaseBody};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_codegen_llvm_kernel::ir::Context;

use crate::compile_hir_to_module;
use crate::error::CodegenError;
use crate::labels;
use crate::test_support::{block_text, compile_errors, function_body, position_of};

/// Name of the function every fixture releases from.
const RELEASE: &str = "release";
/// Name of the per-trait shared release function the fixtures register.
const SHARED_DESTROY: &str = "trait_destroy";
/// The destructor's name as the module spells it.
const DTOR: &str = "Cell::__dtor";
/// The byte count a recorded huge-tier release carries into its call.
const RECORDED_HUGE_BYTES: u64 = 4096;
/// Declaration index of the field sema folded into its parent.
const INLINED_FIELD_INDEX: FieldIndex = FieldIndex::new(0);
/// A literal standing where sema guarantees a pointer.
const NOT_A_POINTER: i128 = 7;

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

fn raw_pointer() -> HirType {
    HirType::Ptr(None)
}

fn dynamic_i32_array() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn add_class(hir: &mut HirProgram, name: &str, fields: Vec<HirField>) -> TypeId {
    hir.add_type(HirTypeDef::Class {
        name: name.into(),
        base: None,
        traits: vec![],
        fields,
        methods: vec![],
        type_params: vec![],
        type_args: vec![],
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

/// `class Cell { n : i32 }`.
fn add_cell_class(hir: &mut HirProgram) -> TypeId {
    let field = HirField {
        name: "n".into(),
        ty: HirType::I32,
        span: sp(),
        visibility: Visibility::Public,
    };
    add_class(hir, "Cell", vec![field])
}

fn add_trait(hir: &mut HirProgram) -> TypeId {
    hir.add_type(HirTypeDef::Trait {
        name: "Shape".into(),
        type_params: vec![],
        methods: vec![],
        extends: vec![],
        span: sp(),
    })
}

/// `Cell::__dtor(self)`, the destructor an owned-object release runs first.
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

/// `fn name(p : param_ty) { <release> }`.
fn release_function(name: &str, param_ty: HirType, release: HirStmtKind) -> HirFunction {
    HirFunction {
        name: name.into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: param_ty,
            ..Default::default()
        }],
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![HirStmt::new(release, sp())], sp()),
        span: sp(),
        ..Default::default()
    }
}

/// The body of `release(p : param_ty)` once `release` has been given `p`.
fn released_body(
    mut hir: HirProgram,
    param_ty: HirType,
    release: impl FnOnce(HirExpr) -> HirStmtKind,
) -> String {
    let operand = param_expr(param_ty.clone());
    hir.push_function(release_function(RELEASE, param_ty, release(operand)));
    function_body(&module_ir(&hir), RELEASE)
}

/// A program with trait `Shape` implemented by `Cell`, and, when asked, the
/// per-trait shared release function sema synthesizes.
fn trait_program(with_shared_destroy: bool) -> (HirProgram, TypeId) {
    let mut hir = HirProgram::new();
    let shape = add_trait(&mut hir);
    let cell = add_cell_class(&mut hir);
    hir.trait_impl_closure.insert(shape, vec![cell]);
    if with_shared_destroy {
        let mut shared = release_function(
            SHARED_DESTROY,
            raw_pointer(),
            HirStmtKind::DropTraitObject {
                trait_id: shape,
                ptr: param_expr(raw_pointer()),
                nullable: true,
            },
        );
        shared.set_trait_release_body(TraitReleaseBody::Dispatcher);
        let destroy = hir.push_function(shared);
        hir.trait_destroy_fns.insert(shape, destroy);
    }
    (hir, shape)
}

/// The errors compiling `fn release() { <release of an i32 literal> }` refuses
/// with.
fn errors_releasing_a_non_pointer(
    release: impl FnOnce(HirExpr) -> HirStmtKind,
) -> Vec<CodegenError> {
    let operand = HirExpr::new(
        HirNodeId::new(0),
        sp(),
        HirType::I32,
        HirExprKind::IntLiteral(NOT_A_POINTER),
    );
    let mut hir = HirProgram::new();
    hir.push_function(HirFunction {
        name: RELEASE.into(),
        return_type: HirType::Unit,
        effective_return_type: HirType::Unit,
        body: HirBlock::new(vec![HirStmt::new(release(operand), sp())], sp()),
        span: sp(),
        ..Default::default()
    });
    compile_errors(&hir)
}

/// `class Outer { inner : own Cell }` with `inner` folded into its parent, and
/// `fn release(p : own Outer) { free p.inner }`.
fn inlined_child_program() -> HirProgram {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let child_ty = HirType::HeapOwned(Box::new(HirType::User(cell)));
    let inner = HirField {
        name: "inner".into(),
        ty: child_ty.clone(),
        span: sp(),
        visibility: Visibility::Public,
    };
    let outer = add_class(&mut hir, "Outer", vec![inner]);
    hir.inline_fields
        .insert(outer, HashSet::from([INLINED_FIELD_INDEX]));
    let outer_ty = HirType::HeapOwned(Box::new(HirType::User(outer)));
    let field = HirExpr::new(
        HirNodeId::new(1),
        sp(),
        child_ty,
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(param_expr(outer_ty.clone())),
            INLINED_FIELD_INDEX,
            outer,
        )),
    );
    hir.push_function(release_function(
        RELEASE,
        outer_ty,
        HirStmtKind::Free(field),
    ));
    hir
}

/// A raw pointer is the libc allocation itself: freed as-is, with no null
/// test (`free(NULL)` is a no-op) and no walk back to an array header.
#[test]
fn test_lower_free_raw_pointer_releases_through_libc_without_header_walk() {
    let body = released_body(HirProgram::new(), raw_pointer(), HirStmtKind::Free);
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "a raw pointer is freed by libc — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_ARR_FREE_GUARD_NULL),
        "free(NULL) is a no-op, so no guard — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_ARR_HDR_BASE_GEP),
        "a raw pointer has no array header to walk back to — body:\n{body}"
    );
}

/// A `T[]` may live in the mmap'd tier, which libc `free` must never see.
#[test]
fn test_lower_free_dynamic_array_routes_through_the_tier_dispatcher_not_libc() {
    let body = released_body(HirProgram::new(), dynamic_i32_array(), HirStmtKind::Free);
    assert!(
        body.contains(&format!("@{}(", symbol::HUGE_FREE)),
        "a dynamic array is released through the tier dispatcher — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{}(", symbol::FREE)),
        "a dynamic array never reaches libc free directly — body:\n{body}"
    );
}

/// The null test comes first; only past it does the release step back to the
/// header base, and the join block carries no release of its own.
#[test]
fn test_lower_free_dynamic_array_walks_back_to_the_header_only_past_the_null_guard() {
    let body = released_body(HirProgram::new(), dynamic_i32_array(), HirStmtKind::Free);
    assert!(
        body.contains(labels::LL_ARR_FREE_GUARD_NULL),
        "the release is entered through a null test — body:\n{body}"
    );
    let work = block_text(&body, labels::LL_ARR_FREE_WORK_BB);
    let header_at = position_of(&work, labels::LL_ARR_HDR_BASE_GEP);
    let release_at = position_of(&work, &format!("@{}(", symbol::HUGE_FREE));
    assert!(
        header_at < release_at,
        "the base is computed before it is released — work block:\n{work}"
    );
    let done = block_text(&body, labels::LL_ARR_FREE_DONE_BB);
    assert!(
        !done.contains(symbol::HUGE_FREE),
        "the join block must not release a second time — join block:\n{done}"
    );
}

/// Sema rejects a non-pointer operand; reaching codegen with one is a typed
/// internal error naming the site, never a panic.
#[test]
fn test_lower_free_non_pointer_operand_is_refused_with_a_typed_error() {
    let errors = errors_releasing_a_non_pointer(HirStmtKind::Free);
    assert!(
        errors
            .iter()
            .any(|e| e.to_string().contains("free: expected a pointer")),
        "got: {errors:?}"
    );
}

/// An inlined child goes away with its parent, and sema deletes every release
/// over one: a release that still names it is refused rather than handed to the
/// allocator as an interior pointer.
#[test]
fn test_lower_free_inlined_field_is_refused_with_a_typed_error() {
    let errors = compile_errors(&inlined_child_program());
    assert!(
        errors
            .iter()
            .any(|e| e.to_string().contains("names an inlined field")),
        "got: {errors:?}"
    );
}

/// A non-nullable owned object is released unconditionally.
#[test]
fn test_lower_drop_owned_object_non_nullable_has_no_null_guard() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropOwnedObject {
        class_id: Some(cell),
        ptr,
        nullable: false,
    });
    assert!(
        !body.contains(labels::LL_DROP_OWNED_IS_NULL),
        "a non-null owner needs no null test — body:\n{body}"
    );
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "the object is still freed — body:\n{body}"
    );
}

/// A nullable owner is tested before it is released, and the release sits in
/// the guarded block only.
#[test]
fn test_lower_drop_owned_object_nullable_releases_only_inside_the_null_guard() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropOwnedObject {
        class_id: Some(cell),
        ptr,
        nullable: true,
    });
    assert!(
        body.contains(labels::LL_DROP_OWNED_IS_NULL),
        "a nullable owner is tested against null — body:\n{body}"
    );
    let work = block_text(&body, labels::LL_DROP_OWNED_DO_BB);
    assert!(
        work.contains(&format!("@{}(", symbol::FREE)),
        "the release lives in the guarded block — work block:\n{work}"
    );
    let join = block_text(&body, labels::LL_DROP_OWNED_END_BB);
    assert!(
        !join.contains(&format!("@{}(", symbol::FREE)),
        "the join block must not release a null owner — join block:\n{join}"
    );
}

/// The destructor is part of the guarded teardown, not a call made on a
/// possibly-null pointer before the test.
#[test]
fn test_lower_drop_owned_object_nullable_runs_the_destructor_inside_the_guard() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    hir.push_function(cell_destructor(cell));
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropOwnedObject {
        class_id: Some(cell),
        ptr,
        nullable: true,
    });
    let work = block_text(&body, labels::LL_DROP_OWNED_DO_BB);
    let destructor_at = position_of(&work, DTOR);
    let free_at = position_of(&work, &format!("@{}(", symbol::FREE));
    assert!(
        destructor_at < free_at,
        "the destructor runs before the storage goes — work block:\n{work}"
    );
    let join = block_text(&body, labels::LL_DROP_OWNED_END_BB);
    assert!(
        !join.contains(DTOR),
        "the join block must not run a destructor — join block:\n{join}"
    );
}

/// A release that names no class has no destructor to run, even when the
/// program holds one.
#[test]
fn test_lower_drop_owned_object_without_a_class_runs_no_destructor() {
    let mut hir = HirProgram::new();
    let cell = add_cell_class(&mut hir);
    hir.push_function(cell_destructor(cell));
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropOwnedObject {
        class_id: None,
        ptr,
        nullable: false,
    });
    assert!(
        !body.contains(DTOR),
        "no class is named, so no destructor — body:\n{body}"
    );
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "the storage is still freed — body:\n{body}"
    );
}

#[test]
fn test_lower_drop_owned_object_non_pointer_operand_is_refused_with_a_typed_error() {
    let errors = errors_releasing_a_non_pointer(|ptr| HirStmtKind::DropOwnedObject {
        class_id: None,
        ptr,
        nullable: false,
    });
    assert!(
        errors.iter().any(|e| e
            .to_string()
            .contains("drop_owned_object: expected a pointer")),
        "got: {errors:?}"
    );
}

/// Outside the shared function, a trait release is one call to it; the
/// function is built null-safe, so a nullable operand needs no test here.
#[test]
fn test_lower_drop_trait_object_outside_the_shared_function_calls_it() {
    let (hir, shape) = trait_program(true);
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropTraitObject {
        trait_id: shape,
        ptr,
        nullable: true,
    });
    assert!(
        body.contains(&format!("@{SHARED_DESTROY}(")),
        "the release is a call to the shared function — body:\n{body}"
    );
    assert!(
        !body.contains("switch"),
        "the dispatch is not repeated at each site — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_TRAIT_DROP_IS_NULL),
        "the shared function carries the null test — body:\n{body}"
    );
}

/// The one statement left in the shared function is its own body, which
/// lowers the dispatch under the null test instead of calling itself.
#[test]
fn test_lower_drop_trait_object_inside_the_shared_function_lowers_the_dispatch() {
    let (hir, _) = trait_program(true);
    let body = function_body(&module_ir(&hir), SHARED_DESTROY);
    assert!(
        body.contains("switch"),
        "the shared function holds the tag dispatch — body:\n{body}"
    );
    assert!(
        body.contains(labels::LL_TRAIT_DROP_IS_NULL),
        "a nullable release is guarded — body:\n{body}"
    );
    assert!(
        !body.contains(&format!("@{SHARED_DESTROY}(")),
        "the shared function must not recurse into itself — body:\n{body}"
    );
}

/// Without a shared function the dispatch is inlined, and a nullable
/// operand wraps it in the null guard.
#[test]
fn test_lower_drop_trait_object_inline_nullable_dispatches_inside_the_guard() {
    let (hir, shape) = trait_program(false);
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropTraitObject {
        trait_id: shape,
        ptr,
        nullable: true,
    });
    let guard_at = position_of(&body, labels::LL_TRAIT_DROP_IS_NULL);
    let switch_at = position_of(&body, "switch");
    assert!(
        guard_at < switch_at,
        "the null test precedes the dispatch — body:\n{body}"
    );
    let work = block_text(&body, labels::LL_TRAIT_DROP_DO_BB);
    assert!(
        work.contains("switch"),
        "the dispatch lives in the guarded block — work block:\n{work}"
    );
}

#[test]
fn test_lower_drop_trait_object_inline_non_nullable_dispatches_without_a_guard() {
    let (hir, shape) = trait_program(false);
    let body = released_body(hir, raw_pointer(), |ptr| HirStmtKind::DropTraitObject {
        trait_id: shape,
        ptr,
        nullable: false,
    });
    assert!(
        body.contains("switch"),
        "the dispatch is emitted inline — body:\n{body}"
    );
    assert!(
        !body.contains(labels::LL_TRAIT_DROP_IS_NULL),
        "a non-null trait object needs no null test — body:\n{body}"
    );
}

/// A headered buffer is released from `ptr - ARRAY_HEADER_SIZE`, inside the
/// null guard.
#[test]
fn test_lower_drop_array_with_header_releases_from_the_header_base() {
    let body = released_body(HirProgram::new(), raw_pointer(), |ptr| {
        HirStmtKind::DropArray {
            ptr,
            has_header: true,
            free_size: None,
        }
    });
    let work = block_text(&body, labels::LL_ARR_FREE_WORK_BB);
    assert!(
        work.contains(labels::LL_ARR_HDR_BASE_GEP),
        "the base is the header, not the user pointer — work block:\n{work}"
    );
}

/// A headerless buffer is its own allocation base; stepping back would free
/// an interior address.
#[test]
fn test_lower_drop_array_without_header_releases_the_pointer_itself() {
    let body = released_body(HirProgram::new(), raw_pointer(), |ptr| {
        HirStmtKind::DropArray {
            ptr,
            has_header: false,
            free_size: None,
        }
    });
    assert!(
        !body.contains(labels::LL_ARR_HDR_BASE_GEP),
        "a headerless buffer has no header to step back over — body:\n{body}"
    );
    assert!(
        body.contains(&format!("@{}(", symbol::FREE)),
        "the buffer is freed — body:\n{body}"
    );
}

/// Header base first, then the huge-tier release carrying the recorded size.
#[test]
fn test_lower_drop_array_with_header_and_recorded_size_unmaps_from_the_base() {
    let body = released_body(HirProgram::new(), raw_pointer(), |ptr| {
        HirStmtKind::DropArray {
            ptr,
            has_header: true,
            free_size: Some(RECORDED_HUGE_BYTES),
        }
    });
    let work = block_text(&body, labels::LL_ARR_FREE_WORK_BB);
    let header_at = position_of(&work, labels::LL_ARR_HDR_BASE_GEP);
    let release_at = position_of(&work, &format!("@{}(", symbol::HUGE_FREE));
    assert!(
        header_at < release_at,
        "the base is computed before the unmap — work block:\n{work}"
    );
    assert!(
        work.contains(&format!("i64 {RECORDED_HUGE_BYTES}")),
        "the unmap names the recorded size — work block:\n{work}"
    );
}
