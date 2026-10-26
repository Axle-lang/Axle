//! Primitive bound-method dispatch finalisation.
//!
//! Pipeline role: a structural retarget that runs once after generic
//! instantiation, before the safety walkers and codegen.
//!
//! Inside a bounded generic body (`class Caller<T : Marker> { fn apply(item :
//! T) { … item.mark() … } }`) a method call on the type parameter is lowered
//! to [`HirCallTarget::TraitMethod`]: in the template the receiver is
//! `TypeParam(idx)`, so the only thing known is the bound trait's contract
//! slot. Instantiation clones that body and substitutes the receiver type to
//! the concrete type argument, but leaves the call **target** untouched — so
//! `Caller<i32>.apply`'s body still carries `TraitMethod(Marker, …)` with an
//! `i32` receiver.
//!
//! A primitive carries no leading `__type_id` RTTI word, so trait dispatch
//! has no row for it (`trait_dispatch_rows` is keyed on concrete *classes*) and
//! codegen would hit an empty dispatch table. When the substituted receiver
//! is a primitive that satisfies the bound through an `impl Self` body, this
//! pass retargets the call to that primitive's static `impl Self` function
//! ([`crate::hir_builder::expr::dispatch::calls::trait_fallback::impl_self_fn_for`]),
//! mirroring `try_impl_self_method`: an ordinary value-self `Function` call
//! codegen lowers with no RTTI. A class type argument keeps its RTTI-backed
//! `TraitMethod` — its receiver type never matches an `impl Self` receiver,
//! so it is left untouched.
//!
//! Entry invariant: runs on a fully instantiated `HirProgram` whose
//! `impl_self_methods` table is final. Exit invariant: no `TraitMethod` call
//! survives with a receiver that has an `impl Self` body — every such call is
//! a static `Function` call.

use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirProgram, ImplSelfMethod};

use crate::hir_builder::expr::dispatch::calls::trait_fallback::impl_self_fn_for;

/// Retarget every primitive-receiver `TraitMethod` call to the receiver's
/// `impl Self` body. Idempotent: a second run finds only `Function` targets.
pub(crate) fn run(program: &mut HirProgram) {
    if program.impl_self_methods.is_empty() {
        return;
    }
    // Move the table aside so the function bodies can be walked mutably while
    // the resolver reads it — the two `HirProgram` fields would otherwise
    // alias. Restored before returning.
    let methods = mem::take(&mut program.impl_self_methods);
    let mut rw = Retargeter { methods: &methods };
    for f in &mut program.functions {
        rw.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        rw.visit_lambda(l);
    }
    program.set_impl_self_methods(methods);
}

struct Retargeter<'a> {
    methods: &'a [ImplSelfMethod],
}

impl<'a> HirVisitMut for Retargeter<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            if let HirCallTarget::TraitMethod { trait_id, .. } = call.target {
                // The receiver leads the trait call's arg list (its
                // `__type_id` would select the dispatch row). A primitive
                // receiver has no header — retarget to its `impl Self` body.
                if let Some(recv_ty) = call.args.first().map(|a| a.ty.clone()) {
                    if let Some(fid) = impl_self_fn_for(self.methods, trait_id, &recv_ty) {
                        call.target = HirCallTarget::Function(fid);
                    }
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType,
        TypeId,
    };

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn call_expr(target: HirCallTarget, recv_ty: HirType) -> HirExpr {
        let recv = HirExpr::new(HirNodeId::new(1), sp(), recv_ty, HirExprKind::SelfExpr);
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target,
                args: vec![recv],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn program_with_call(target: HirCallTarget, recv_ty: HirType) -> HirProgram {
        let mut p = HirProgram::new();
        p.impl_self_methods.push(ImplSelfMethod {
            trait_id: TypeId::new(3),
            receiver: HirType::I32,
            function: FunctionId::new(7),
        });
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call_expr(target, recv_ty))),
                sp(),
            )],
            sp(),
        );
        p.functions.push(HirFunction {
            body,
            ..Default::default()
        });
        p
    }

    fn call_target_of(p: &HirProgram) -> HirCallTarget {
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected a return");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("expected a call");
        };
        c.target.clone()
    }

    #[test]
    fn test_run_retargets_primitive_trait_method_to_impl_self() {
        let mut p = program_with_call(
            HirCallTarget::TraitMethod {
                trait_id: TypeId::new(3),
                method_index: 0,
            },
            HirType::I32,
        );
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::Function(f) if f == FunctionId::new(7)
        ));
    }

    #[test]
    fn test_run_leaves_class_receiver_trait_method_untouched() {
        // A `User` receiver has no `impl Self` row — its RTTI `TraitMethod`
        // dispatch stays as-is.
        let original = HirCallTarget::TraitMethod {
            trait_id: TypeId::new(3),
            method_index: 0,
        };
        let mut p = program_with_call(original.clone(), HirType::User(TypeId::new(9)));
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::TraitMethod { trait_id, method_index }
                if trait_id == TypeId::new(3) && method_index == 0
        ));
    }
}
