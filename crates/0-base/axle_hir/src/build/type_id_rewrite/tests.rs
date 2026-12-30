//! Behaviour tests of the `TypeId` rewrite walker.

use std::collections::HashMap;

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, BuiltinId, HirNodeId, LocalId, MethodId};
use axle_hir_core::ops::{ArithOp, CastKind, CmpOp};
use axle_hir_core::positions::{FieldIndex, TraitMethodIndex, VariantIndex};
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::{
    AccessBytes, ArrayBulkMode, HirAllocStrategy, LentArguments, RefcountAtomicity,
};

use super::*;
use crate::expr::HirExprKind;
use crate::expr::{Capture, CaptureMode, CaptureSource, EnvTier, OwnedEnvField};
use crate::stmt::{FillByte, HirBlock, ReleasedStorage};

fn tid(n: u32) -> TypeId {
    TypeId::new(n)
}

/// Build a rewriter that maps type id 3→11 (identity elsewhere) and run
/// `body` — mirrors the stdlib-remap configuration.
#[allow(clippy::wildcard_enum_match_arm)]
fn with_map3to11(body: &mut HirBlock, ids: &mut NodeIdAllocator) {
    let mut map = HashMap::new();
    map.insert(tid(3), tid(11));
    let map_tid = |id: TypeId| map.get(&id).copied().unwrap_or(id);
    let map_ty = |t: &HirType| match t {
        HirType::User(i) => HirType::User(map_tid(*i)),
        other => other.clone(),
    };
    let id_fid = |f: FunctionId| f;
    let id_sid = |s: StringId| s;
    let mut rw = HirTypeIdRewrite {
        ids,
        map_tid: &map_tid,
        map_ty: &map_ty,
        map_fid: &id_fid,
        map_sid: &id_sid,
        rewrite_match_arms: true,
    };
    rw.visit_block(body);
}

/// A bare, un-typed leaf expression — used where a test only cares
/// about the field it inspects afterwards, not the expression itself.
fn dummy_expr(ty: HirType) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, HirExprKind::SelfExpr)
}

/// Build a rewriter (type id 3→11 always; fn id 5→20 and string id
/// 2→9 gated by `remap_fid`/`remap_sid` so a test can prove the
/// *identity* path too) and hand it to `run` to drive against
/// whatever HIR fragment the caller captures by reference.
///
/// Every map lives on this function's stack frame — `run` only ever
/// receives a short-lived `&mut HirTypeIdRewrite`, so no lifetime
/// juggling leaks into the call sites.
#[allow(clippy::wildcard_enum_match_arm)]
fn with_full_rewrite<R>(
    ids: &mut NodeIdAllocator,
    remap_fid: bool,
    remap_sid: bool,
    rewrite_match_arms: bool,
    run: impl FnOnce(&mut HirTypeIdRewrite) -> R,
) -> R {
    let map_tid = |id: TypeId| if id == tid(3) { tid(11) } else { id };
    let map_ty = |t: &HirType| match t {
        HirType::User(i) => HirType::User(map_tid(*i)),
        other => other.clone(),
    };
    let map_fid = |f: FunctionId| {
        if remap_fid && f == FunctionId::new(5) {
            FunctionId::new(20)
        } else {
            f
        }
    };
    let map_sid = |s: StringId| {
        if remap_sid && s == StringId::new(2) {
            StringId::new(9)
        } else {
            s
        }
    };
    let mut rw = HirTypeIdRewrite {
        ids,
        map_tid: &map_tid,
        map_ty: &map_ty,
        map_fid: &map_fid,
        map_sid: &map_sid,
        rewrite_match_arms,
    };
    run(&mut rw)
}

#[test]
#[allow(clippy::wildcard_enum_match_arm)]
fn test_rewrite_retargets_field_origin_and_reallocs_ids() {
    let mut block = HirBlock::empty(Span::dummy());
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::SelfExpr,
    );
    block.result = Some(Box::new(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::Field(crate::expr::HirFieldExpr {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: tid(3),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    )));
    let mut ids = NodeIdAllocator::new(100);
    with_map3to11(&mut block, &mut ids);
    let field = block.result.as_ref().unwrap();
    assert_eq!(field.ty, HirType::User(tid(11)));
    match &field.kind {
        HirExprKind::Field(f) => assert_eq!(f.origin, tid(11)),
        _ => panic!("expected Field"),
    }
    assert!(ids.high_water() >= 101, "a fresh node id was minted");
}

#[test]
fn test_rewrite_retargets_call_target_class() {
    let mut t = HirCallTarget::Method {
        class: tid(3),
        method: MethodId::new(1),
    };
    let map = {
        let mut m = HashMap::new();
        m.insert(tid(3), tid(11));
        m
    };
    let map_tid = |id: TypeId| map.get(&id).copied().unwrap_or(id);
    let map_ty = |t: &HirType| t.clone();
    let id_fid = |f: FunctionId| f;
    let id_sid = |s: StringId| s;
    let mut ids = NodeIdAllocator::new(0);
    let mut rw = HirTypeIdRewrite {
        ids: &mut ids,
        map_tid: &map_tid,
        map_ty: &map_ty,
        map_fid: &id_fid,
        map_sid: &id_sid,
        rewrite_match_arms: true,
    };
    rw.visit_call_target(&mut t);
    assert!(matches!(
        t,
        HirCallTarget::Method { class, method }
            if class == tid(11) && method == MethodId::new(1)
    ));
}

#[test]
fn test_rewrite_retargets_arith_and_cmp_unified_ty() {
    // A template-typed `unified_ty` surviving un-remapped in an instance
    // body would make codegen coerce operands against the stale template
    // id — a silent miscompile. Both binary payloads carrying the field
    // must retarget it.
    fn user3(kind: HirExprKind) -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(tid(3)),
            kind,
        ))
    }
    let arith = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::ArithBinary(crate::expr::HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: user3(HirExprKind::SelfExpr),
            rhs: user3(HirExprKind::SelfExpr),
            unified_ty: HirType::User(tid(3)),
            signedness: ScalarSignedness::default(),
            exactness: Default::default(),
        }),
    );
    let mut block = HirBlock::empty(Span::dummy());
    block.result = Some(Box::new(HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::CmpBinary(crate::expr::HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(arith),
            rhs: user3(HirExprKind::SelfExpr),
            unified_ty: HirType::User(tid(3)),
            signedness: ScalarSignedness::default(),
        }),
    )));
    let mut ids = NodeIdAllocator::new(0);
    with_map3to11(&mut block, &mut ids);
    let HirExprKind::CmpBinary(cmp) = &block.result.as_ref().unwrap().kind else {
        unreachable!("test fixture set a CmpBinary result above");
    };
    assert_eq!(cmp.unified_ty, HirType::User(tid(11)));
    let HirExprKind::ArithBinary(arith) = &cmp.lhs.kind else {
        unreachable!("test fixture nested an ArithBinary lhs above");
    };
    assert_eq!(arith.unified_ty, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_reclaim_slot_cleanup_class() {
    // A `ReclaimSlot` whose cleanup embeds a template class id must have
    // that id remapped in lock-step with `FreeArray` — otherwise a
    // reclaim of a generic element would run its destructor against a
    // stale template class id.
    let place = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::SelfExpr,
    );
    let stmt = HirStmt::new(
        crate::stmt::HirStmtKind::ReclaimSlot {
            place,
            cleanup: axle_hir_core::verdict::ArrayElementCleanup::DtorThenFree(tid(3)),
        },
        Span::dummy(),
    );
    let mut block = HirBlock::new(vec![stmt], Span::dummy());
    let mut ids = NodeIdAllocator::new(0);
    with_map3to11(&mut block, &mut ids);
    let crate::stmt::HirStmtKind::ReclaimSlot { cleanup, .. } = &block.stmts[0].kind else {
        unreachable!("test fixture pushed a ReclaimSlot above");
    };
    assert_eq!(
        *cleanup,
        axle_hir_core::verdict::ArrayElementCleanup::DtorThenFree(tid(11))
    );
}

// ── visit_stmt: the compiler-inserted teardown statements ──────────
//
// Each of these embeds a class/enum id used at scope-exit to pick a
// destructor / refcount / free path. A missed remap here fires the
// teardown of the STALE (pre-remap) class — for a stdlib generic
// instantiation that is a destructor call against the wrong vtable.

#[test]
fn test_rewrite_retargets_stack_dtor_class() {
    let mut stmt = HirStmt::new(
        HirStmtKind::StackDtor {
            class: tid(3),
            ptr: dummy_expr(HirType::User(tid(3))),
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::StackDtor { class, .. } = &stmt.kind else {
        unreachable!("test fixture built a StackDtor above");
    };
    assert_eq!(*class, tid(11));
}

#[test]
fn test_rewrite_retargets_drop_owned_object_class_when_some() {
    let mut stmt = HirStmt::new(
        HirStmtKind::DropOwnedObject {
            class_id: Some(tid(3)),
            ptr: dummy_expr(HirType::User(tid(3))),
            nullable: false,
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::DropOwnedObject { class_id, .. } = &stmt.kind else {
        unreachable!("test fixture built a DropOwnedObject above");
    };
    assert_eq!(*class_id, Some(tid(11)));
}

/// Anti-regression for `tid_opt`: a `None` class id (a POD-payload
/// `HeapOwned<T>`, no destructor to run) must stay `None` — treating
/// it as an implicit `TypeId(0)` would smuggle the unresolved
/// sentinel into codegen (CONV-025).
#[test]
fn test_rewrite_leaves_drop_owned_object_none_class_untouched() {
    let mut stmt = HirStmt::new(
        HirStmtKind::DropOwnedObject {
            class_id: None,
            ptr: dummy_expr(HirType::I32),
            nullable: false,
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::DropOwnedObject { class_id, .. } = &stmt.kind else {
        unreachable!("test fixture built a DropOwnedObject above");
    };
    assert_eq!(*class_id, None);
}

/// A trait-typed teardown dispatches on the trait's id; in a monomorphised
/// instance body that id must move with the rest of the layout, or the switch
/// reads the wrong declarer closure.
#[test]
fn test_rewrite_retargets_drop_trait_object_trait() {
    let mut stmt = HirStmt::new(
        HirStmtKind::DropTraitObject {
            trait_id: tid(3),
            ptr: dummy_expr(HirType::User(tid(3))),
            nullable: false,
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::DropTraitObject { trait_id, .. } = &stmt.kind else {
        unreachable!("test fixture built a DropTraitObject above");
    };
    assert_eq!(*trait_id, tid(11));
}

#[test]
fn test_rewrite_retargets_trait_object_element_cleanup() {
    let mut stmt = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: dummy_expr(HirType::I32),
            element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::TraitObject(tid(3)),
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::FreeArray {
        element_cleanup, ..
    } = &stmt.kind
    else {
        unreachable!("test fixture built a FreeArray above");
    };
    assert_eq!(
        *element_cleanup,
        axle_hir_core::verdict::ArrayElementCleanup::TraitObject(tid(11))
    );
}

#[test]
fn test_rewrite_retargets_drop_enum_payload_enum_ty() {
    let mut stmt = HirStmt::new(
        HirStmtKind::DropEnumPayload {
            storage: ReleasedStorage::Local(LocalId::new(0)),
            enum_ty: tid(3),
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::DropEnumPayload { enum_ty, .. } = &stmt.kind else {
        unreachable!("test fixture built a DropEnumPayload above");
    };
    assert_eq!(*enum_ty, tid(11));
}

#[test]
fn test_rewrite_retargets_free_array_refcount_dec_class() {
    let mut stmt = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: dummy_expr(HirType::I32),
            element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(
                Some(tid(3)),
                RefcountAtomicity::default(),
            ),
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::FreeArray {
        element_cleanup, ..
    } = &stmt.kind
    else {
        unreachable!("test fixture built a FreeArray above");
    };
    assert_eq!(
        *element_cleanup,
        axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(
            Some(tid(11)),
            RefcountAtomicity::default()
        )
    );
}

/// A `None`-carrying / class-free cleanup variant has no id to remap —
/// it must survive the rewrite byte-for-byte.
#[test]
fn test_rewrite_leaves_free_array_string_cleanup_untouched() {
    let mut stmt = HirStmt::new(
        HirStmtKind::FreeArray {
            ptr: dummy_expr(HirType::String),
            element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::FreeString,
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::FreeArray {
        element_cleanup, ..
    } = &stmt.kind
    else {
        unreachable!("test fixture built a FreeArray above");
    };
    assert_eq!(
        *element_cleanup,
        axle_hir_core::verdict::ArrayElementCleanup::FreeString
    );
}

#[test]
fn test_rewrite_retargets_array_fill_elem_ty() {
    let mut stmt = HirStmt::new(
        HirStmtKind::ArrayFill(crate::stmt::HirArrayFillStmt {
            dst: dummy_expr(HirType::User(tid(3))),
            elem_ty: HirType::User(tid(3)),
            range: crate::expr::HirRangeBinary {
                inclusive: false,
                lo: Box::new(dummy_expr(HirType::I32)),
                hi: Box::new(dummy_expr(HirType::I32)),
                signedness: Default::default(),
            },
            value: dummy_expr(HirType::I32),
            fill_byte: FillByte::Const(0),
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::ArrayFill(af) = &stmt.kind else {
        unreachable!("test fixture built an ArrayFill above");
    };
    assert_eq!(af.elem_ty, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_array_copy_elem_ty() {
    let mut stmt = HirStmt::new(
        HirStmtKind::ArrayCopy(crate::stmt::HirArrayCopyStmt {
            dst: dummy_expr(HirType::User(tid(3))),
            src: dummy_expr(HirType::User(tid(3))),
            elem_ty: HirType::User(tid(3)),
            range: crate::expr::HirRangeBinary {
                inclusive: false,
                lo: Box::new(dummy_expr(HirType::I32)),
                hi: Box::new(dummy_expr(HirType::I32)),
                signedness: Default::default(),
            },
            lower_mode: ArrayBulkMode::RuntimeIntrinsic,
            bounds: axle_hir_core::verdict::BulkBounds::Proven,
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::ArrayCopy(ac) = &stmt.kind else {
        unreachable!("test fixture built an ArrayCopy above");
    };
    assert_eq!(ac.elem_ty, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_array_move_elem_ty() {
    let mut stmt = HirStmt::new(
        HirStmtKind::ArrayMove(crate::stmt::HirArrayMoveStmt {
            dst: dummy_expr(HirType::User(tid(3))),
            src: dummy_expr(HirType::User(tid(3))),
            elem_ty: HirType::User(tid(3)),
            range: crate::expr::HirRangeBinary {
                inclusive: false,
                lo: Box::new(dummy_expr(HirType::I32)),
                hi: Box::new(dummy_expr(HirType::I32)),
                signedness: Default::default(),
            },
            dst_offset: 0,
            src_offset: 1,
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::ArrayMove(am) = &stmt.kind else {
        unreachable!("test fixture built an ArrayMove above");
    };
    assert_eq!(am.elem_ty, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_throw_class_when_some() {
    let mut stmt = HirStmt::new(
        HirStmtKind::Throw(crate::stmt::HirThrowStmt {
            value: dummy_expr(HirType::User(tid(3))),
            thrown_class: Some(tid(3)),
            value_owned: false,
            withheld: Vec::new(),
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::Throw(t) = &stmt.kind else {
        unreachable!("test fixture built a Throw above");
    };
    assert_eq!(t.thrown_class, Some(tid(11)));
}

/// A non-class throw (e.g. an unresolved throw the abort path
/// handles) carries no class id — it must stay `None`, not gain one.
#[test]
fn test_rewrite_leaves_throw_none_class_untouched() {
    let mut stmt = HirStmt::new(
        HirStmtKind::Throw(crate::stmt::HirThrowStmt {
            value: dummy_expr(HirType::I32),
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::Throw(t) = &stmt.kind else {
        unreachable!("test fixture built a Throw above");
    };
    assert_eq!(t.thrown_class, None);
}

#[test]
fn test_rewrite_retargets_drop_closure_env_field_tys_and_owned_class() {
    // A monomorphised closure-env teardown must retarget both the
    // environment field types (a captured `User(template)` → the instance
    // type) and each co-owned field's class id — otherwise the env-free
    // path GEPs the wrong layout / destructs the wrong class.
    let mut stmt = HirStmt::new(
        HirStmtKind::DropClosureEnv {
            storage: ReleasedStorage::Local(LocalId::new(0)),
            tier: EnvTier::Heap,
            field_tys: vec![HirType::User(tid(3)), HirType::I32],
            owned_fields: vec![
                OwnedEnvField {
                    index: FieldIndex::new(0),
                    class_id: Some(tid(3)),
                    nullability: Default::default(),
                },
                OwnedEnvField {
                    index: FieldIndex::new(1),
                    class_id: None,
                    nullability: Default::default(),
                },
            ],
        },
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::DropClosureEnv {
        field_tys,
        owned_fields,
        ..
    } = &stmt.kind
    else {
        unreachable!("test fixture built a DropClosureEnv above");
    };
    assert_eq!(field_tys[0], HirType::User(tid(11)), "captured T remaps");
    assert_eq!(field_tys[1], HirType::I32, "a concrete field is untouched");
    assert_eq!(
        owned_fields[0].class_id,
        Some(tid(11)),
        "the co-owned field's class id remaps"
    );
    assert_eq!(
        owned_fields[1].class_id, None,
        "a class-free owned field stays None (never the TypeId(0) sentinel)"
    );
}

#[test]
fn test_rewrite_retargets_super_call_base_ctor_via_fid_map() {
    let mut stmt = HirStmt::new(
        HirStmtKind::SuperCall(crate::stmt::HirSuperCall {
            args: Vec::new(),
            base_ctor: Some(FunctionId::new(5)),
            ..Default::default()
        }),
        Span::dummy(),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_stmt(&mut stmt));
    let HirStmtKind::SuperCall(sc) = &stmt.kind else {
        unreachable!("test fixture built a SuperCall above");
    };
    assert_eq!(sc.base_ctor, Some(FunctionId::new(20)));
}

// ── visit_lvalue / visit_call_target / visit_catch_clause /
//    visit_match_arm / visit_resource_decl ──────────────────────────

#[test]
fn test_rewrite_retargets_lvalue_field_origin() {
    let mut lvalue = HirLValue::Field {
        receiver: Box::new(dummy_expr(HirType::User(tid(3)))),
        index: FieldIndex::new(2),
        origin: tid(3),
        bytes: AccessBytes::default(),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_lvalue(&mut lvalue)
    });
    let HirLValue::Field { origin, .. } = &lvalue else {
        unreachable!("test fixture built a Field lvalue above");
    };
    assert_eq!(*origin, tid(11));
}

#[test]
fn test_rewrite_retargets_call_target_constructor_and_trait_method() {
    let mut ctor = HirCallTarget::Constructor(tid(3));
    let mut trait_method = HirCallTarget::TraitMethod {
        trait_id: tid(3),
        method_index: TraitMethodIndex::new(1),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_call_target(&mut ctor);
        rw.visit_call_target(&mut trait_method);
    });
    assert!(matches!(ctor, HirCallTarget::Constructor(c) if c == tid(11)));
    assert!(matches!(
        trait_method,
        HirCallTarget::TraitMethod { trait_id, method_index }
            if trait_id == tid(11) && method_index == TraitMethodIndex::new(1)
    ));
}

/// The id-free call-target variants (`Builtin` here) have nothing to
/// remap — proves the wildcard no-op arm doesn't accidentally zero or
/// otherwise mutate them.
#[test]
fn test_rewrite_leaves_builtin_call_target_untouched() {
    let mut target = HirCallTarget::Builtin(BuiltinId::new(4));
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_call_target(&mut target)
    });
    assert!(matches!(target, HirCallTarget::Builtin(id) if id == BuiltinId::new(4)));
}

#[test]
fn test_rewrite_retargets_catch_clause_exception_types() {
    let mut clause = HirCatchClause {
        exception_types: vec![HirType::User(tid(3)), HirType::I32],
        variable: LocalId::new(0),
        variable_name: "e".to_string(),
        body: HirBlock::empty(Span::dummy()),
        span: Span::dummy(),
        frame_field: None,
        binding_owned: false,
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_catch_clause(&mut clause)
    });
    assert_eq!(clause.exception_types[0], HirType::User(tid(11)));
    assert_eq!(clause.exception_types[1], HirType::I32);
}

#[test]
fn test_rewrite_retargets_struct_pattern_class_id_recursively() {
    let mut arm = HirMatchArm {
        pattern: HirPattern::Struct {
            class_id: tid(3),
            fields: vec![(
                FieldIndex::new(0),
                HirPattern::Struct {
                    class_id: tid(3),
                    fields: Vec::new(),
                },
            )],
        },
        guard: None,
        body: dummy_expr(HirType::Unit),
        span: Span::dummy(),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_match_arm(&mut arm)
    });
    let HirPattern::Struct { class_id, fields } = &arm.pattern else {
        unreachable!("test fixture built a Struct pattern above");
    };
    assert_eq!(*class_id, tid(11));
    let HirPattern::Struct {
        class_id: nested_id,
        ..
    } = &fields[0].1
    else {
        unreachable!("test fixture nested a Struct sub-pattern above");
    };
    assert_eq!(
        *nested_id,
        tid(11),
        "the nested sub-pattern's class id must remap too"
    );
}

#[test]
fn test_rewrite_retargets_enum_variant_pattern_enum_ty() {
    let mut arm = HirMatchArm {
        pattern: HirPattern::EnumVariant {
            enum_ty: tid(3),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            bindings: Vec::new(),
        },
        guard: None,
        body: dummy_expr(HirType::Unit),
        span: Span::dummy(),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_match_arm(&mut arm)
    });
    let HirPattern::EnumVariant { enum_ty, .. } = &arm.pattern else {
        unreachable!("test fixture built an EnumVariant pattern above");
    };
    assert_eq!(*enum_ty, tid(11));
}

#[test]
fn test_rewrite_retargets_or_pattern_sub_patterns() {
    let mut arm = HirMatchArm {
        pattern: HirPattern::Or(vec![
            HirPattern::EnumVariant {
                enum_ty: tid(3),
                variant_index: VariantIndex::new(0),
                discriminant: 0,
                bindings: Vec::new(),
            },
            HirPattern::Wildcard,
        ]),
        guard: None,
        body: dummy_expr(HirType::Unit),
        span: Span::dummy(),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| {
        rw.visit_match_arm(&mut arm)
    });
    let HirPattern::Or(subs) = &arm.pattern else {
        unreachable!("test fixture built an Or pattern above");
    };
    let HirPattern::EnumVariant { enum_ty, .. } = &subs[0] else {
        unreachable!("test fixture built an EnumVariant sub-pattern above");
    };
    assert_eq!(*enum_ty, tid(11));
    assert!(matches!(subs[1], HirPattern::Wildcard));
}

#[test]
fn test_rewrite_retargets_heap_alloc_ty() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::HeapAlloc(crate::expr::HirAllocation {
            ctor: Default::default(),
            ty: tid(3),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            escape: Default::default(),
            ctor_fid: Some(FunctionId::new(5)),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
    assert_eq!(expr.ty, HirType::User(tid(11)));
    let HirExprKind::HeapAlloc(a) = &expr.kind else {
        unreachable!("test fixture built a HeapAlloc above");
    };
    assert_eq!(a.ty, tid(11));
    assert_eq!(
        a.ctor_fid,
        Some(FunctionId::new(20)),
        "a monomorphised body must retarget the resolved ctor the way it retargets the class"
    );
}

#[test]
fn test_rewrite_retargets_arena_alloc_ty() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::ArenaAlloc(crate::expr::HirArenaAllocation {
            ty: tid(3),
            args: Vec::new(),
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
            ctor: Default::default(),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::ArenaAlloc(a) = &expr.kind else {
        unreachable!("test fixture built an ArenaAlloc above");
    };
    assert_eq!(a.ty, tid(11));
}

#[test]
fn test_rewrite_retargets_struct_init_ty() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::StructInit(crate::expr::HirStructInit {
            ty: tid(3),
            fields: Vec::new(),
            name_span: Span::dummy(),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::StructInit(s) = &expr.kind else {
        unreachable!("test fixture built a StructInit above");
    };
    assert_eq!(s.ty, tid(11));
}

#[test]
fn test_rewrite_retargets_new_array_elem_ty() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::NewArray(crate::expr::HirNewArray {
            elem: HirType::User(tid(3)),
            count: Box::new(dummy_expr(HirType::I32)),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::NewArray(m) = &expr.kind else {
        unreachable!("test fixture built a NewArray above");
    };
    assert_eq!(m.elem, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_enum_ctor_enum_ty() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::EnumCtor {
            enum_ty: tid(3),
            variant_index: VariantIndex::new(0),
            discriminant: 0,
            payload: Vec::new(),
        },
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::EnumCtor { enum_ty, .. } = &expr.kind else {
        unreachable!("test fixture built an EnumCtor above");
    };
    assert_eq!(*enum_ty, tid(11));
}

#[test]
fn test_rewrite_retargets_scoped_path_namespace() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::ScopedPath {
            namespace: tid(3),
            name: "Variant".to_string(),
        },
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::ScopedPath { namespace, .. } = &expr.kind else {
        unreachable!("test fixture built a ScopedPath above");
    };
    assert_eq!(*namespace, tid(11));
}

#[test]
fn test_rewrite_retargets_cast_to_type() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::User(tid(3)),
        HirExprKind::Cast(crate::expr::HirCastExpr {
            expr: Box::new(dummy_expr(HirType::I32)),
            to: HirType::User(tid(3)),
            kind: CastKind::Reinterpret,
            signedness: Default::default(),
            narrowing_fit: Default::default(),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::Cast(c) = &expr.kind else {
        unreachable!("test fixture built a Cast above");
    };
    assert_eq!(c.to, HirType::User(tid(11)));
}

#[test]
fn test_rewrite_retargets_type_check_against() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::TypeCheck(crate::expr::HirTypeCheck {
            expr: Box::new(dummy_expr(HirType::User(tid(3)))),
            against: tid(3),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::TypeCheck(t) = &expr.kind else {
        unreachable!("test fixture built a TypeCheck above");
    };
    assert_eq!(t.against, tid(11));
}

#[test]
fn test_rewrite_retargets_string_literal_via_sid_map() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::String,
        HirExprKind::StringLiteral(StringId::new(2)),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, true, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::StringLiteral(sid) = &expr.kind else {
        unreachable!("test fixture built a StringLiteral above");
    };
    assert_eq!(*sid, StringId::new(9));
}

/// A `StringId` in *pattern* position is the same build-relative id as one
/// in expression position, and rides the same map. Left unmapped, a stdlib
/// arm compares the scrutinee against whichever string inherited the slot
/// in the merged interner — a wrong answer with a green build.
#[test]
fn test_rewrite_retargets_string_pattern_via_sid_map() {
    let mut arm = crate::expr::HirMatchArm {
        pattern: HirPattern::StringLiteral {
            value: StringId::new(2),
            scrutinee_nullable: false,
        },
        guard: None,
        body: HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        ),
        span: Span::dummy(),
    };
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, true, true, |rw| {
        rw.visit_match_arm(&mut arm)
    });
    let HirPattern::StringLiteral { value, .. } = &arm.pattern else {
        unreachable!("test fixture built a StringLiteral pattern above");
    };
    assert_eq!(*value, StringId::new(9));
}

#[test]
fn test_rewrite_retargets_match_type_arms_when_enabled() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::MatchType(crate::expr::HirMatchType {
            scrutinee_ty: HirType::User(tid(3)),
            arms: vec![crate::expr::HirMatchTypeArm {
                pattern: HirMatchTypePattern::Exact(HirType::User(tid(3))),
                body: dummy_expr(HirType::Unit),
                unsupported: None,
            }],
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::MatchType(mt) = &expr.kind else {
        unreachable!("test fixture built a MatchType above");
    };
    assert_eq!(mt.scrutinee_ty, HirType::User(tid(11)));
    let HirMatchTypePattern::Exact(exact) = &mt.arms[0].pattern else {
        unreachable!("test fixture built an Exact arm pattern above");
    };
    assert_eq!(*exact, HirType::User(tid(11)));
}

/// `rewrite_match_arms: false` (the substitution config) rewrites the
/// scrutinee unconditionally but leaves the arm patterns for a later
/// per-arm resolution — proves the toggle actually gates the loop
/// rather than being dead configuration.
#[test]
fn test_rewrite_leaves_match_type_arms_untouched_when_disabled() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::MatchType(crate::expr::HirMatchType {
            scrutinee_ty: HirType::User(tid(3)),
            arms: vec![crate::expr::HirMatchTypeArm {
                pattern: HirMatchTypePattern::Exact(HirType::User(tid(3))),
                body: dummy_expr(HirType::Unit),
                unsupported: None,
            }],
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, false, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::MatchType(mt) = &expr.kind else {
        unreachable!("test fixture built a MatchType above");
    };
    assert_eq!(
        mt.scrutinee_ty,
        HirType::User(tid(11)),
        "the scrutinee type rewrites unconditionally"
    );
    let HirMatchTypePattern::Exact(exact) = &mt.arms[0].pattern else {
        unreachable!("test fixture built an Exact arm pattern above");
    };
    assert_eq!(
        *exact,
        HirType::User(tid(3)),
        "arm patterns stay unrewritten when rewrite_match_arms is false"
    );
}

#[test]
fn test_rewrite_retargets_refcount_inc_class_when_some() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::RefcountInc {
            nullability: Default::default(),
            class_id: Some(tid(3)),
            inner: Box::new(dummy_expr(HirType::User(tid(3)))),
            atomicity: RefcountAtomicity::default(),
        },
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::RefcountInc { class_id, .. } = &expr.kind else {
        unreachable!("test fixture built a RefcountInc above");
    };
    assert_eq!(*class_id, Some(tid(11)));
}

#[test]
fn test_rewrite_leaves_refcount_dec_none_class_untouched() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::RefcountDec {
            nullability: Default::default(),
            class_id: None,
            inner: Box::new(dummy_expr(HirType::Unit)),
            atomicity: RefcountAtomicity::default(),
            last_drop: Default::default(),
        },
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, false, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::RefcountDec { class_id, .. } = &expr.kind else {
        unreachable!("test fixture built a RefcountDec above");
    };
    assert_eq!(*class_id, None);
}

#[test]
fn test_rewrite_retargets_coro_create_frame_type_and_resume_fid() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::CoroCreate(crate::expr::HirCoroCreate {
            resume: FunctionId::new(5),
            frame_type: tid(3),
            args: Vec::new(),
            lent_arguments: LentArguments::default(),
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::CoroCreate(cc) = &expr.kind else {
        unreachable!("test fixture built a CoroCreate above");
    };
    assert_eq!(cc.frame_type, tid(11));
    assert_eq!(cc.resume, FunctionId::new(20));
}

#[test]
fn test_rewrite_retargets_fn_value_via_fid_map() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::FnValue(FunctionId::new(5)),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::FnValue(fid) = &expr.kind else {
        unreachable!("test fixture built an FnValue above");
    };
    assert_eq!(*fid, FunctionId::new(20));
}

#[test]
fn test_rewrite_retargets_closure_fid_and_capture_types() {
    let mut expr = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Closure(crate::expr::HirClosure {
            escape: Default::default(),
            fid: FunctionId::new(5),
            captures: vec![Capture {
                source: CaptureSource::Local(LocalId::new(0)),
                ty: HirType::User(tid(3)),
                mode: CaptureMode::ByValueCopy,
                refcount_on_capture: false,
                nullability: Default::default(),
            }],
            env_tier: EnvTier::Stack,
        }),
    );
    let mut ids = NodeIdAllocator::new(0);
    with_full_rewrite(&mut ids, true, false, true, |rw| rw.visit_expr(&mut expr));
    let HirExprKind::Closure(c) = &expr.kind else {
        unreachable!("test fixture built a Closure above");
    };
    assert_eq!(c.fid, FunctionId::new(20));
    assert_eq!(c.captures[0].ty, HirType::User(tid(11)));
}
