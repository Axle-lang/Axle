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
//! is a primitive whose impl block supplies the method, this pass retargets
//! the call to that static body
//! ([`crate::hir_builder::expr::dispatch::calls::trait_fallback::impl_method_fid`]),
//! mirroring `try_impl_method`: an ordinary value-self `Function` call
//! codegen lowers with no RTTI. A class type argument keeps its RTTI-backed
//! `TraitMethod` — its receiver type never matches an impl-block receiver,
//! so it is left untouched.
//!
//! Entry invariant: runs on a fully instantiated `HirProgram` whose
//! `impl_methods` table is final. Exit invariant: no `TraitMethod` call
//! survives with a **value** receiver that has an impl-block body — every
//! such call is a static `Function` call. A struct receiver takes `self` by
//! pointer and is left to the box path.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef, ImplMethod,
    TypeId,
};

/// Retarget every primitive-receiver `TraitMethod` call to the receiver's
/// impl-block body. Idempotent: a second run finds only `Function` targets.
pub(crate) fn run(program: &mut HirProgram) {
    if program.impl_methods.is_empty() {
        return;
    }
    let mut retargeter = Retargeter::new(&program.impl_methods, &program.types);
    for f in &mut program.functions {
        retargeter.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        retargeter.visit_lambda(l);
    }
}

struct Retargeter<'a> {
    methods: &'a [ImplMethod],
    contracts: HashMap<TypeId, Vec<&'a str>>,
    enums: HashSet<TypeId>,
}

impl<'a> Retargeter<'a> {
    fn new(methods: &'a [ImplMethod], types: &'a [(TypeId, HirTypeDef)]) -> Self {
        let contracts = types
            .iter()
            .filter_map(|(id, def)| match def {
                HirTypeDef::Trait { methods, .. } => {
                    Some((*id, methods.iter().map(|m| m.name.as_str()).collect()))
                }
                _ => None,
            })
            .collect();
        let enums = types
            .iter()
            .filter_map(|(id, def)| matches!(def, HirTypeDef::Enum { .. }).then_some(*id))
            .collect();
        Self {
            methods,
            contracts,
            enums,
        }
    }

    fn method_name(&self, trait_id: TypeId, method_index: u32) -> Option<&str> {
        self.contracts
            .get(&trait_id)
            .and_then(|names| names.get(method_index as usize))
            .copied()
    }

    /// A struct takes `self` by pointer, and this pass retargets only a
    /// receiver the static body reads as a value.
    fn takes_value_self(&self, receiver: &HirType) -> bool {
        match receiver {
            HirType::String => true,
            HirType::User(id) => self.enums.contains(id),
            ty => ty.is_value_primitive(),
        }
    }

    fn fid(&self, trait_id: TypeId, receiver: &HirType, method: &str) -> Option<FunctionId> {
        if !self.takes_value_self(receiver) {
            return None;
        }
        self.methods
            .iter()
            .find(|m| m.trait_id == trait_id && &m.receiver == receiver && m.method == method)
            .map(|m| m.function)
    }
}

impl HirVisitMut for Retargeter<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            if let HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } = call.target
            {
                let method = self.method_name(trait_id, method_index);
                let receiver = call.args.first().map(|a| a.ty.clone());
                if let (Some(method), Some(receiver)) = (method, receiver) {
                    if let Some(fid) = self.fid(trait_id, &receiver, method) {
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
        FunctionId, HirBlock, HirCallExpr, HirFunction, HirNodeId, HirStmt, HirStmtKind,
        HirTraitMethod, HirType, HirTypeDef, TypeId,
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

    fn trait_def() -> HirTypeDef {
        HirTypeDef::Trait {
            name: "Marker".into(),
            type_params: vec![],
            methods: vec![HirTraitMethod {
                name: "mark".into(),
                params: vec![],
                return_type: HirType::Unit,
                throws: vec![],
                span: sp(),
                has_default: false,
            }],
            extends: vec![],
            span: sp(),
        }
    }

    fn program_with_call(recv_ty: HirType) -> HirProgram {
        let mut p = HirProgram::new();
        let trait_id = p.push_type(trait_def());
        p.impl_methods.push(ImplMethod {
            trait_id,
            receiver: HirType::I32,
            method: "mark".into(),
            function: FunctionId::new(7),
        });
        let target = HirCallTarget::TraitMethod {
            trait_id,
            method_index: 0,
        };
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
    fn test_run_retargets_primitive_trait_method_to_its_impl_block() {
        let mut p = program_with_call(HirType::I32);
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::Function(f) if f == FunctionId::new(7)
        ));
    }

    #[test]
    fn test_run_leaves_class_receiver_trait_method_untouched() {
        // A `User` receiver has no impl-block row — its RTTI dispatch stays.
        let mut p = program_with_call(HirType::User(TypeId::new(9)));
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::TraitMethod { method_index, .. } if method_index == 0
        ));
    }
}
