//! Value-receiver bound-method dispatch finalisation.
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
//! A primitive, string, struct or enum carries no leading `__type_id` RTTI
//! word, so trait dispatch has no row for it (`trait_dispatch_rows` is keyed on
//! concrete *classes*) and codegen would hit an empty dispatch table. When the
//! substituted receiver is such a value whose impl block supplies the method,
//! this pass retargets the call to that static body, mirroring
//! `try_impl_method`: an ordinary `Function` call codegen lowers with no RTTI.
//! A struct's body takes `self` by pointer, so its receiver is wrapped in
//! `&receiver` as `value_receiver_as_ptr` does at a direct call; every other
//! value is passed as it is. A class type argument keeps its RTTI-backed
//! `TraitMethod` — its receiver type never matches an impl-block receiver, so
//! it is left untouched.
//!
//! Entry invariant: runs on a fully instantiated `HirProgram` whose
//! `impl_methods` table is final. Exit invariant: no `TraitMethod` call
//! survives with a primitive, string, struct or enum receiver that has an
//! impl-block body — every such call is a static `Function` call.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef, ImplMethod,
    NodeIdAllocator, TypeId,
};

/// How an impl-block body reads its `self`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelfShape {
    /// `self` is the value itself.
    Value,
    /// `self` is a pointer to the caller's storage.
    Pointer,
}

/// Retarget every value-receiver `TraitMethod` call to the receiver's
/// impl-block body. Idempotent: a second run finds only `Function` targets.
pub(crate) fn run(program: &mut HirProgram) {
    if program.impl_methods.is_empty() {
        return;
    }
    let ids = program.take_node_id_allocator();
    let mut retargeter = Retargeter::new(&program.impl_methods, &program.types, ids);
    for f in &mut program.functions {
        retargeter.visit_block(&mut f.body);
    }
    for l in &mut program.lambdas {
        retargeter.visit_lambda(l);
    }
    let ids = retargeter.ids;
    program.restore_node_id_allocator(ids);
}

struct Retargeter<'a> {
    methods: &'a [ImplMethod],
    contracts: HashMap<TypeId, Vec<&'a str>>,
    shapes: HashMap<TypeId, SelfShape>,
    ids: NodeIdAllocator,
}

impl<'a> Retargeter<'a> {
    fn new(
        methods: &'a [ImplMethod],
        types: &'a [(TypeId, HirTypeDef)],
        ids: NodeIdAllocator,
    ) -> Self {
        let contracts = types
            .iter()
            .filter_map(|(id, def)| match def {
                HirTypeDef::Trait { methods, .. } => {
                    Some((*id, methods.iter().map(|m| m.name.as_str()).collect()))
                }
                _ => None,
            })
            .collect();
        let shapes = types
            .iter()
            .filter_map(|(id, def)| match def {
                HirTypeDef::Struct { .. } => Some((*id, SelfShape::Pointer)),
                HirTypeDef::Enum { .. } => Some((*id, SelfShape::Value)),
                _ => None,
            })
            .collect();
        Self {
            methods,
            contracts,
            shapes,
            ids,
        }
    }

    fn method_name(&self, trait_id: TypeId, method_index: u32) -> Option<&str> {
        self.contracts
            .get(&trait_id)
            .and_then(|names| names.get(method_index as usize))
            .copied()
    }

    /// `None` for a receiver this pass leaves to RTTI dispatch.
    fn shape(&self, receiver: &HirType) -> Option<SelfShape> {
        match receiver {
            HirType::String => Some(SelfShape::Value),
            HirType::User(id) => self.shapes.get(id).copied(),
            ty => ty.is_value_primitive().then_some(SelfShape::Value),
        }
    }

    fn fid(&self, trait_id: TypeId, receiver: &HirType, method: &str) -> Option<FunctionId> {
        self.methods
            .iter()
            .find(|m| m.trait_id == trait_id && &m.receiver == receiver && m.method == method)
            .map(|m| m.function)
    }

    /// Hand a struct receiver to the body as the pointer its `self` declares.
    fn as_pointer(&mut self, receiver: &mut HirExpr) {
        let HirType::User(id) = receiver.ty else {
            return;
        };
        let pointer = HirType::HeapOwned(Box::new(HirType::User(id)));
        let value = receiver.clone();
        *receiver = HirExpr::new(
            self.ids.fresh(),
            value.span,
            pointer,
            HirExprKind::AddrOf(Box::new(value)),
        );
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
                let method = self.method_name(trait_id, method_index).map(str::to_owned);
                let receiver = call.args.first().map(|a| a.ty.clone());
                if let (Some(method), Some(receiver)) = (method, receiver) {
                    let shape = self.shape(&receiver);
                    if let (Some(shape), Some(fid)) =
                        (shape, self.fid(trait_id, &receiver, &method))
                    {
                        call.target = HirCallTarget::Function(fid);
                        if shape == SelfShape::Pointer {
                            self.as_pointer(&mut call.args[0]);
                        }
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
        program_with_impl(|_| HirType::I32, |_| recv_ty)
    }

    fn struct_def() -> HirTypeDef {
        HirTypeDef::Struct {
            name: "Rect".into(),
            fields: Vec::new(),
            implements: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        }
    }

    /// A program whose one `Marker` impl row equips the type `row_receiver`
    /// names and whose one function calls `Marker::mark` on a receiver of the
    /// type `recv_ty` names. Both closures run before the trait is pushed, so
    /// a type they register keeps the lower id.
    fn program_with_impl(
        row_receiver: impl FnOnce(&mut HirProgram) -> HirType,
        recv_ty: impl FnOnce(&mut HirProgram) -> HirType,
    ) -> HirProgram {
        let mut p = HirProgram::new();
        let row_receiver = row_receiver(&mut p);
        let recv_ty = recv_ty(&mut p);
        let trait_id = p.push_type(trait_def());
        p.impl_methods.push(ImplMethod {
            trait_id,
            receiver: row_receiver,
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

    fn struct_receiver(p: &mut HirProgram) -> HirType {
        if p.types.is_empty() {
            p.push_type(struct_def());
        }
        HirType::User(p.types[0].0)
    }

    fn rect_program() -> HirProgram {
        program_with_impl(struct_receiver, struct_receiver)
    }

    #[test]
    fn test_run_retargets_string_receiver_to_its_impl_block() {
        let mut p = program_with_impl(|_| HirType::String, |_| HirType::String);
        run(&mut p);
        assert!(matches!(call_target_of(&p), HirCallTarget::Function(_)));
    }

    #[test]
    fn test_run_retargets_struct_receiver_and_passes_it_by_pointer() {
        let mut p = rect_program();
        let rect = p.types[0].0;
        run(&mut p);
        let HirStmtKind::Return(Some(e)) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected a return");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("expected a call");
        };
        assert!(matches!(c.target, HirCallTarget::Function(_)));
        assert!(
            matches!(c.args[0].kind, HirExprKind::AddrOf(_)),
            "a struct body takes `self` by pointer"
        );
        assert_eq!(
            c.args[0].ty,
            HirType::HeapOwned(Box::new(HirType::User(rect)))
        );
    }

    #[test]
    fn test_run_publishes_the_node_ids_it_minted() {
        let mut p = rect_program();
        let before = p.node_id_watermark();
        run(&mut p);
        assert!(p.node_id_watermark() > before);
    }
}
