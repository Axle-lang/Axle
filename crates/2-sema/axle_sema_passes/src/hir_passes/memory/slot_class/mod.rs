//! Phase 2 pass — annotate `HirParameter.slot_class` and
//! `HirLocal.slot_class` on every function and lambda body.
//!
//! Codegen consults the annotation to pick between `Direct` (LLVM
//! SSA value, no alloca) and `Alloca` (entry-block alloca, mem2reg-
//! friendly). The decision depends on whether the binding is mutated or has
//! its address taken, and, for a local, on whether its type is an aggregate
//! that must live in memory — facts the HIR walkers already know how to
//! extract.
//!
//! Locals follow the same rules as parameters: a `let x = expr;` whose body
//! never reassigns `x` and never takes `&x` is a write-once binding, and the
//! init's SSA value can replace every read of `x` directly.
//!
//! With no `Assign(Local(x), …)` anywhere in the function, dominance is
//! automatic — sema's scoping rejects use-before-decl, so the decl's def site
//! dominates every later read regardless of intervening control flow (loops,
//! branches).
//!
//! Mutated locals stay on the alloca path; the existing
//! `local_load_cache` already collapses straight-line reloads at
//! -O0 and mem2reg cleans the rest at -O1+.
//!
//! The analysis lives in sema (not codegen re-walking the HIR) so the
//! "sema decides shapes, codegen consumes them" responsibility line
//! stays intact.

mod mutation_visitor;

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::SlotClass;

use axle_hir::program::{HirFunction, HirLambda, HirLocal, HirParameter, HirProgram};
use axle_hir::visitor::HirVisit;

use mutation_visitor::MutationVisitor;

/// Walk every function and lambda body, downgrade params and locals that are
/// **not** mutated and **not** address-taken from the default
/// [`SlotClass::Alloca`] to [`SlotClass::Direct`].
///
/// The default-`Alloca` choice from
/// `HirParameter::slot_class` / `HirLocal::slot_class` `Default`
/// impls makes ad-hoc HIR fixtures (test code) compile correctly
/// without going through this pass; the pass only downgrades, never
/// upgrades.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        annotate_function(f);
    }
    for l in &mut program.lambdas {
        annotate_lambda(l);
    }
}

/// Classify the params and locals of one function from what its body mutates.
fn annotate_function(f: &mut HirFunction) {
    let mut mutations = MutationVisitor::default();
    mutations.visit_block(&f.body);
    apply_params(&mut f.params, &mutations.params_mutated);
    apply_locals(&mut f.locals, &mutations.locals_mutated);
}

/// Classify the params of one lambda; `HirLambda` carries no `locals` Vec, so
/// there are no locals to classify.
fn annotate_lambda(l: &mut HirLambda) {
    let mut mutations = MutationVisitor::default();
    mutations.visit_block(&l.body);
    apply_params(&mut l.params, &mutations.params_mutated);
}

fn apply_params(params: &mut [HirParameter], mutated: &HashSet<ParamId>) {
    for p in params {
        // A by-address parameter's storage is the caller's (or its private copy),
        // read and written through the incoming pointer; there is no register
        // value to keep.
        let lives_in_memory = p.passing.is_through_pointer();
        let class = match lives_in_memory || mutated.contains(&p.id) {
            true => SlotClass::Alloca,
            false => SlotClass::Direct,
        };
        p.set_slot_class(class);
    }
}

fn apply_locals(locals: &mut [HirLocal], mutated: &HashSet<LocalId>) {
    for l in locals {
        // Scalars and pointer-like wrappers get `Direct`: codegen reads them
        // as one SSA value with no addressable storage. Aggregates
        // (`Array<T, N>`, structs, embedded classes) need an alloca because
        // `arr[i]`, `obj.field` lower to GEPs requiring a base pointer.
        let class = match mutated.contains(&l.id) || !l.ty.fits_in_ssa_value() {
            true => SlotClass::Alloca,
            false => SlotClass::Direct,
        };
        l.set_slot_class(class);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId};
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, HirFunctionKind, HirLenSource, IndexSignedness,
        ParamPassing,
    };

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn dummy_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                ownership: OwnershipKind::Borrowed,
                span: Span::dummy(),
                ..Default::default()
            }],
            return_type: HirType::I32,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    #[test]
    fn read_only_param_is_downgraded_to_direct() {
        // fn f(x : i32) : i32 { return x; }
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Direct);
    }

    #[test]
    fn assigned_param_stays_alloca() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    #[test]
    fn addr_of_param_stays_alloca() {
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AddrOf(Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Param(ParamId::new(0)),
            ))),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(addr), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// `let x = 5; let y = x;` — neither local mutated, both
    /// downgrade to `Direct`. Mirrors the read-only-param case.
    #[test]
    fn read_only_local_is_downgraded_to_direct() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        use axle_hir::stmt::HirVariableDecl;
        let int_lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![decl], Span::dummy());
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Direct);
    }

    /// `let x = 5; x = 7;` — local mutated, stays `Alloca`.
    /// `&p[i]` (taking the address of an indexed receiver) marks the
    /// underlying `p` as addressed — the param must stay `Alloca`.
    #[test]
    fn addr_of_indexed_param_marks_root_alloca() {
        use axle_hir_core::ids::TypeId;
        use axle_hir_core::stamp::Stamped;

        use axle_hir::expr::HirIndexExpr;
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
            HirExprKind::Param(ParamId::new(0)),
        );
        let idx = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let index_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AddrOf(Box::new(index_expr)),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(addr), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        // Suppress unused-import lint when TypeId isn't otherwise needed.
        let _ = TypeId::new(0);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    #[test]
    fn assigned_local_stays_alloca() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        use axle_hir::stmt::HirVariableDecl;
        let int_lit = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(5),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "x".into(),
                ty: HirType::I32,
                init: Some(int_lit),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let assign_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let assign_stmt = HirStmt::new(HirStmtKind::Expression(assign_expr), Span::dummy());
        let body = HirBlock::new(vec![decl, assign_stmt], Span::dummy());
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }

    /// `return x;` over parameter 0, the read-only body the cases below share.
    fn returns_param_zero() -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))),
                Span::dummy(),
            )],
            Span::dummy(),
        )
    }

    /// A by-address parameter is read through the caller's storage, so it keeps
    /// its slot even when the body only reads it: the read-only twin of the
    /// `read_only_param_is_downgraded_to_direct` case.
    #[test]
    fn test_annotate_by_address_param_read_only_stays_alloca() {
        let mut f = dummy_fn(returns_param_zero());
        f.params[0].set_passing(ParamPassing::ByAddress);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// A read-only address is a pointer to the caller's copy, so the slot is
    /// memory even though no statement writes the parameter.
    #[test]
    fn test_annotate_read_only_address_param_stays_alloca() {
        let mut f = dummy_fn(returns_param_zero());
        f.params[0].set_passing(ParamPassing::ByReadOnlyAddress);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// An array is addressed by GEP, so it needs memory even when nothing writes
    /// it. Its scalar twin is `read_only_local_is_downgraded_to_direct`.
    #[test]
    fn test_annotate_array_local_read_only_stays_alloca() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        let mut f = dummy_fn(HirBlock::new(Vec::new(), Span::dummy()));
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "a".into(),
            ty: HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            },
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }

    /// `x++` writes the local's own slot, so the local is not a write-once value.
    #[test]
    fn test_annotate_incremented_local_stays_alloca() {
        use axle_hir_core::ids::LocalId;
        use axle_hir_core::ops::IncDecOp;

        use axle_hir::expr::HirIncDecExpr;
        use axle_hir::program::HirLocal;
        let bump = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(0)),
                op: IncDecOp::PreInc,
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(bump), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }

    /// `&x` hands out an address into the local's slot, so the slot must stay
    /// addressable even though the local is never assigned.
    #[test]
    fn test_annotate_address_taken_local_stays_alloca() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        let addr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::AddrOf(Box::new(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(LocalId::new(0)),
            ))),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(addr), Span::dummy())],
            Span::dummy(),
        );
        let mut f = dummy_fn(body);
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }

    /// `<receiver>.field#0 = 1;` as one statement, the write the two field cases
    /// differ on only by the receiver's type.
    fn field_store(receiver: HirExpr, origin: axle_hir_core::ids::TypeId) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: 0,
            origin,
            bytes: AccessBytes::default(),
        };
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }

    /// A field write through a by-value struct parameter writes the parameter's
    /// own bytes, so the parameter must keep its memory.
    #[test]
    fn test_annotate_field_write_through_a_struct_param_stays_alloca() {
        use axle_hir_core::ids::TypeId;
        let point = TypeId::new(0);
        let receiver = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(point),
            HirExprKind::Param(ParamId::new(0)),
        );
        let mut f = dummy_fn(HirBlock::new(
            vec![field_store(receiver, point)],
            Span::dummy(),
        ));
        f.params[0].ty = HirType::User(point);
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// A field write through a `HeapOwned` local writes the object it points at;
    /// the local's slot holds only the pointer, so it stays a direct value.
    #[test]
    fn test_annotate_field_write_through_a_heap_owned_local_stays_direct() {
        use axle_hir_core::ids::{LocalId, TypeId};

        use axle_hir::program::HirLocal;
        let node = TypeId::new(0);
        let receiver = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::heap_owned_class(node),
            HirExprKind::Local(LocalId::new(0)),
        );
        let mut f = dummy_fn(HirBlock::new(
            vec![field_store(receiver, node)],
            Span::dummy(),
        ));
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "o".into(),
            ty: HirType::heap_owned_class(node),
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Direct);
    }

    /// `x++` on a parameter writes its slot, so the parameter keeps the memory a
    /// write needs.
    #[test]
    fn test_annotate_incremented_param_stays_alloca() {
        use axle_hir_core::ops::IncDecOp;

        use axle_hir::expr::HirIncDecExpr;
        let bump = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Param(ParamId::new(0)),
                op: IncDecOp::PreInc,
            }),
        );
        let mut f = dummy_fn(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(bump), Span::dummy())],
            Span::dummy(),
        ));
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// `x = 1` inside an `if` body is still a write to the parameter: the walk
    /// descends into nested blocks, so a conditional write is not missed.
    #[test]
    fn test_annotate_param_assigned_in_a_nested_block_stays_alloca() {
        use axle_hir::stmt::HirIfStmt;
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
                    Span::dummy(),
                ),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut f = dummy_fn(HirBlock::new(vec![branch], Span::dummy()));
        annotate_function(&mut f);
        assert_eq!(f.params[0].slot_class, SlotClass::Alloca);
    }

    /// The local twin of the case above: a local written only inside a nested
    /// block is not write-once, so it keeps its slot.
    #[test]
    fn test_annotate_local_assigned_in_a_nested_block_stays_alloca() {
        use axle_hir_core::ids::LocalId;

        use axle_hir::program::HirLocal;
        use axle_hir::stmt::HirIfStmt;
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(7),
                )),
            }),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
                    Span::dummy(),
                ),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut f = dummy_fn(HirBlock::new(vec![branch], Span::dummy()));
        f.locals.push(HirLocal {
            id: LocalId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            span: Span::dummy(),
            ..Default::default()
        });
        annotate_function(&mut f);
        assert_eq!(f.locals[0].slot_class, SlotClass::Alloca);
    }
}
