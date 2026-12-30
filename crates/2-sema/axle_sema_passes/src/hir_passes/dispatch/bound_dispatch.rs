//! Bound-method dispatch finalisation: a call through a type parameter, once
//! the parameter is a known type.
//!
//! Pipeline role: a structural retarget that runs once after generic
//! instantiation, before the safety walkers and codegen.
//!
//! Inside a bounded generic body (`class Caller<T : Marker> { fn apply(item :
//! T) { … item.mark() … } }`) a method call on the type parameter is lowered
//! to [`HirCallTarget::TraitMethod`]: in the template the receiver is
//! `TypeParam(idx)`, so the only thing known is the bound trait's contract
//! slot.
//!
//! Instantiation clones that body and substitutes the receiver type to
//! the concrete type argument, but leaves the call **target** untouched — so
//! `Caller<i32>.apply`'s body still carries `TraitMethod(Marker, …)` with an
//! `i32` receiver.
//!
//! Two receivers have exactly one body to run, and the call becomes a static
//! `Function` call to it:
//!
//! * **A value** — primitive, `string`, `struct` or `enum` — carries no
//!   `__type_id`, so dispatch has no row for it and codegen would hit an empty
//!   table. Its body is the method an impl block gives it, or, for a struct or
//!   enum naming the trait in its header, its own method or the default grafted
//!   onto it ([`ValueTypeBodies`]). A struct's body takes `self` by pointer, so
//!   the receiver is wrapped in `&receiver` as `value_receiver_as_ptr` does at
//!   a direct call; the other values pass as they are.
//! * **A class** whose instances and descendants all run one body for the
//!   method ([`SoleClassBodies`]). The dispatch has a single answer, and a
//!   static call is what lets the ownership walks prove what the callee
//!   returns.
//!
//! A class with an overriding descendant keeps its RTTI-backed `TraitMethod`.
//!
//! Entry invariant: runs on a fully instantiated `HirProgram` whose
//! `impl_methods` table is final. Exit invariant: no `TraitMethod` call
//! survives with a value receiver that has an impl-block body, nor with a
//! class receiver that has a sole body.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::TraitMethodIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef, ImplMethod, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::sole_class_bodies::SoleClassBodies;
use super::value_type_bodies::ValueTypeBodies;

/// How a static body takes its receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReceiverPassing {
    /// The receiver expression is passed as it is.
    AsIs,
    /// The body reads `self` through a pointer to the caller's storage.
    ByAddress,
}

/// The one body a trait call can be sent to, and how it takes its receiver.
struct StaticBody {
    function: FunctionId,
    receiver: ReceiverPassing,
}

/// Retarget every `TraitMethod` call that has one body to run. Idempotent: a
/// second run finds only `Function` targets.
pub(crate) fn run(program: &mut HirProgram) {
    let ids = program.take_node_id_allocator();
    let bodies = KnownBodies {
        classes: SoleClassBodies::of(program),
        values: ValueTypeBodies::of(program),
    };
    let mut retargeter = Retargeter::new(&program.impl_methods, &program.types, ids, bodies);
    for f in &mut program.functions {
        retargeter.visit_block(&mut f.body);
    }
    let ids = retargeter.ids;
    program.restore_node_id_allocator(ids);
}

struct Retargeter<'a> {
    /// The impl-block arms, one row per `(trait, receiver, method)`.
    impl_methods: &'a [ImplMethod],
    /// Each trait's contract, as method names in contract order.
    contracts: HashMap<TypeId, Vec<&'a str>>,
    /// How the body of a struct or enum takes its receiver.
    value_types: HashMap<TypeId, ReceiverPassing>,
    /// Mints the node of a receiver wrapped by address.
    ids: NodeIdAllocator,
    bodies: KnownBodies,
}

/// The bodies read off the program before the walk, for the receivers no impl
/// block covers.
struct KnownBodies {
    /// A class's sole body for a trait method.
    classes: SoleClassBodies,
    /// The bodies a struct or enum runs for the traits its header names.
    values: ValueTypeBodies,
}

impl<'a> Retargeter<'a> {
    fn new(
        impl_methods: &'a [ImplMethod],
        types: &'a [(TypeId, HirTypeDef)],
        ids: NodeIdAllocator,
        bodies: KnownBodies,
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
        let value_types = types
            .iter()
            .filter_map(|(id, def)| match def {
                HirTypeDef::Struct { .. } => Some((*id, ReceiverPassing::ByAddress)),
                HirTypeDef::Enum { .. } => Some((*id, ReceiverPassing::AsIs)),
                _ => None,
            })
            .collect();
        Self {
            impl_methods,
            contracts,
            value_types,
            ids,
            bodies,
        }
    }

    /// The name of method `method_index` of `trait_id`'s contract.
    fn method_name(&self, trait_id: TypeId, method_index: TraitMethodIndex) -> Option<&str> {
        self.contracts
            .get(&trait_id)
            .and_then(|names| names.get(method_index.index()))
            .copied()
    }

    /// How a value of type `receiver` is handed to an impl-block body; `None`
    /// for a type that is not a value.
    fn value_passing(&self, receiver: &HirType) -> Option<ReceiverPassing> {
        match receiver {
            HirType::String => Some(ReceiverPassing::AsIs),
            HirType::User(id) => self.value_types.get(id).copied(),
            ty => ty.is_value_primitive().then_some(ReceiverPassing::AsIs),
        }
    }

    /// The body a value `receiver` runs for `method_index`: the method an impl
    /// block gives it, else, for a struct or enum, the one its header answers
    /// the trait with.
    fn value_body(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
        receiver: &HirType,
    ) -> Option<StaticBody> {
        let passing = self.value_passing(receiver)?;
        let method = self.method_name(trait_id, method_index)?;
        let from_a_block = self.impl_methods.iter().find(|arm| {
            arm.trait_id == trait_id && &arm.receiver == receiver && arm.method == method
        });
        let function = match (from_a_block, receiver) {
            (Some(arm), _) => arm.function,
            (None, HirType::User(id)) => self.bodies.values.get(trait_id, method_index, *id)?,
            (None, _) => return None,
        };
        Some(StaticBody {
            function,
            receiver: passing,
        })
    }

    /// The only body a class `receiver` can run for `method_index`. A value
    /// type is never asked: its dispatch row is its trait box's unbox shim,
    /// which takes the box rather than the value.
    fn class_body(
        &self,
        trait_id: TypeId,
        method_index: TraitMethodIndex,
        receiver: &HirType,
    ) -> Option<StaticBody> {
        if self.value_passing(receiver).is_some() {
            return None;
        }
        let class = receiver.peel_class_id()?;
        let function = self.bodies.classes.get(trait_id, method_index, class)?;
        Some(StaticBody {
            function,
            receiver: ReceiverPassing::AsIs,
        })
    }

    /// Send `call` to its one body, if it has one.
    fn retarget(&mut self, call: &mut HirCallExpr) {
        let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = call.target
        else {
            return;
        };
        let Some(receiver) = call.args.first().map(|arg| arg.ty.clone()) else {
            return;
        };
        let Some(body) = self
            .value_body(trait_id, method_index, &receiver)
            .or_else(|| self.class_body(trait_id, method_index, &receiver))
        else {
            return;
        };
        call.target = HirCallTarget::Function(body.function);
        if body.receiver == ReceiverPassing::ByAddress {
            self.take_address_of(&mut call.args[0]);
        }
    }

    /// Replace the struct value `receiver` by `&receiver`, the pointer the
    /// body's `self` declares.
    fn take_address_of(&mut self, receiver: &mut HirExpr) {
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
            self.retarget(call);
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirCallExpr;
    use axle_hir::program::{HirFunction, HirTraitMethod, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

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
                receiver: None,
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
            traits: Vec::new(),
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
            method_index: TraitMethodIndex::new(0),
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
        let caller = p.functions.last().expect("the program has a caller");
        let HirStmtKind::Return(Some(e)) = &caller.body.stmts[0].kind else {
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
            HirCallTarget::TraitMethod { method_index, .. } if method_index == TraitMethodIndex::new(0)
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

    /// `Marker` is implemented by the class `Base`; `Derived extends Base` and
    /// declares its own `mark` when `overrides`. The one function calls
    /// `Marker::mark` on a `Base` receiver.
    fn class_program(overrides: bool) -> (HirProgram, FunctionId) {
        let mut p = HirProgram::new();
        let trait_id = p.push_type(trait_def());
        let mark = p.push_function(HirFunction {
            name: axle_hir_core::naming::llvm_name("Base", "mark"),
            ..Default::default()
        });
        let base = p.push_type(HirTypeDef::Class {
            name: "Base".into(),
            base: None,
            traits: vec![trait_id],
            fields: Vec::new(),
            methods: vec![mark],
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let derived_methods = if overrides {
            vec![p.push_function(HirFunction {
                name: axle_hir_core::naming::llvm_name("Derived", "mark"),
                ..Default::default()
            })]
        } else {
            Vec::new()
        };
        p.push_type(HirTypeDef::Class {
            name: "Derived".into(),
            base: Some(base),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: derived_methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let receiver = HirType::HeapOwned(Box::new(HirType::User(base)));
        let target = HirCallTarget::TraitMethod {
            trait_id,
            method_index: TraitMethodIndex::new(0),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(call_expr(target, receiver))),
                sp(),
            )],
            sp(),
        );
        p.functions.push(HirFunction {
            body,
            ..Default::default()
        });
        (p, mark)
    }

    #[test]
    fn test_run_retargets_a_class_receiver_that_has_one_body() {
        let (mut p, mark) = class_program(false);
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::Function(f) if f == mark
        ));
    }

    #[test]
    fn test_run_keeps_the_dispatch_of_a_class_a_descendant_overrides() {
        let (mut p, _) = class_program(true);
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::TraitMethod { .. }
        ));
    }

    /// A struct receiver answers only through an impl-block row for its own
    /// type. The one row here is for `i32`, so the struct call keeps its
    /// dispatch: retargeting it would send the call to a body that does not
    /// take this receiver.
    #[test]
    fn test_run_struct_receiver_without_its_own_impl_row_keeps_its_dispatch() {
        let mut p = program_with_impl(|_| HirType::I32, struct_receiver);
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::TraitMethod { .. }
        ));
    }

    /// A `string` receiver with an `i32` row is the value-side twin of the
    /// case above: a row names one receiver type, and no other value matches it.
    #[test]
    fn test_run_string_receiver_with_a_primitive_row_keeps_its_dispatch() {
        let mut p = program_with_impl(|_| HirType::I32, |_| HirType::String);
        run(&mut p);
        assert!(matches!(
            call_target_of(&p),
            HirCallTarget::TraitMethod { .. }
        ));
    }
}
