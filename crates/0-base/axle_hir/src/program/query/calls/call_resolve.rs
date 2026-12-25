//! Call-target → `FunctionId` resolution — the one canonical positional
//! resolver — and what a call's callee declares, read through it: its
//! receiver, its parameters, the arguments it lets it write.

use std::collections::HashMap;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use crate::expr::{HirCallExpr, HirCallTarget, HirExpr};
use crate::program;
use crate::program::HirProgram;
use crate::program::HirTypeDef;

/// The receiver a call's callee declares.
#[derive(Debug, Clone, Copy)]
pub struct CalleeReceiver<'a> {
    /// The callee's method name, as a diagnostic names it.
    pub method: &'a str,
    /// How the callee takes its receiver: `Mutable` and `Owned` both let it
    /// write the object.
    pub ownership: OwnershipKind,
}

impl CalleeReceiver<'_> {
    /// Whether the callee may write the receiver it is handed.
    pub fn may_write(&self) -> bool {
        matches!(
            self.ownership,
            OwnershipKind::Mutable | OwnershipKind::Owned
        )
    }
}

impl HirProgram {
    /// Resolve a call target to its top-level [`FunctionId`] by its
    /// **static positional signature**: a `Function` target directly, a
    /// `Method` via the class's positional method table
    /// ([`Self::resolve_method`]). Every other target — `Constructor`,
    /// `TraitMethod`, `Builtin`, `VectorBuiltin`, `Indirect`, `Import` — has
    /// no single positional signature this resolver indexes, so `None`.
    ///
    /// The one canonical positional call→`FunctionId` resolution. Sema's
    /// ownership / exception / closeable checks read it directly;
    /// `axle_sema_facts::ownership::retention::OwnershipFacts` keeps a standalone
    /// snapshot of the same logic (it outlives a mutable borrow of the
    /// program). A `Constructor` callee is resolved by name at the consumer
    /// that needs it, since it carries no positional method slot.
    pub fn resolve_call_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.resolve_method(class, method).map(|f| f.id))
    }

    /// The receiver a call's callee declares, whichever way the call names it:
    /// a body ([`Self::resolve_call_fid`]) or, for a call through a trait, the
    /// contract's own `self` parameter. `None` for a callee with no receiver
    /// (a static function, a builtin, an indirect call).
    ///
    /// The one door for "does this call let its callee write the receiver", so
    /// the checks, the slot analysis and the editor lint cannot disagree on it.
    pub fn callee_receiver(&self, target: &HirCallTarget) -> Option<CalleeReceiver<'_>> {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            let HirTypeDef::Trait { methods, .. } = self.type_def(*trait_id) else {
                return None;
            };

            let contract = methods.get(*method_index as usize)?;
            return contract.receiver.map(|ownership| CalleeReceiver {
                method: &contract.name,
                ownership,
            });
        }

        let callee = self.function(self.resolve_call_fid(target)?);
        let receiver = callee
            .receiver_param()
            .and_then(|id| callee.params.iter().find(|p| p.id == id))?;
        Some(CalleeReceiver {
            method: &callee.name,
            ownership: receiver.ownership,
        })
    }

    /// The arguments of `call` that its callee may write: the ones it takes as
    /// `mut`, receiver included, and the buffer a body-less store writes
    /// through ([`HirCallTarget::written_argument`]). Empty for any other
    /// callee that names no body or contract (an indirect call, a constructor).
    ///
    /// The one door for "which of these arguments does the call let the callee
    /// write", beside [`Self::callee_receiver`], which asks it of the receiver
    /// alone.
    pub fn lent_arguments<'a>(&'a self, call: &'a HirCallExpr) -> Vec<&'a HirExpr> {
        let lent_receiver = self
            .callee_receiver(&call.target)
            .filter(|receiver| receiver.ownership == OwnershipKind::Mutable)
            .and_then(|_| call.args.first());
        let lent_values = self
            .bound_value_arguments(call)
            .filter(|(param, _)| param.ownership == OwnershipKind::Mutable)
            .map(|(_, argument)| argument);
        let written_buffer = call.written_argument();
        lent_receiver
            .into_iter()
            .chain(lent_values)
            .chain(written_buffer)
            .collect()
    }

    /// Each value argument of `call` beside the parameter it is bound to, the
    /// receiver left out on both sides.
    ///
    /// The two shapes of a callee disagree on where the receiver sits: a body
    /// lists `self` as its first parameter, a trait contract lists none
    /// ([`HirTraitMethod::receiver`](program::HirTraitMethod::receiver) holds
    /// it), while the call's arguments lead with the receiver either way.
    /// Pairing the two lists by position without this door binds every
    /// argument of a trait call to its neighbour's parameter.
    pub fn bound_value_arguments<'a>(
        &'a self,
        call: &'a HirCallExpr,
    ) -> impl Iterator<Item = (&'a program::HirParameter, &'a HirExpr)> + 'a {
        let params = self.callee_params(&call.target);
        let through_a_contract = matches!(call.target, HirCallTarget::TraitMethod { .. });
        let contract_receiver_slots =
            usize::from(through_a_contract && self.callee_receiver(&call.target).is_some());
        params
            .iter()
            .zip(call.args.iter().skip(contract_receiver_slots))
            .filter(|(param, _)| param.name != naming::SELF_PARAM_NAME)
    }

    /// The parameters a call's callee declares: a body's, receiver first, or a
    /// trait contract's value parameters for a call through the trait (the
    /// contract lists no receiver; pair them with arguments through
    /// [`Self::bound_value_arguments`]). Empty when the target names neither.
    pub fn callee_params(&self, target: &HirCallTarget) -> &[program::HirParameter] {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            return match self.type_def(*trait_id) {
                HirTypeDef::Trait { methods, .. } => methods
                    .get(*method_index as usize)
                    .map_or(&[], |contract| &contract.params[..]),
                HirTypeDef::Struct { .. }
                | HirTypeDef::Class { .. }
                | HirTypeDef::Exception { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => &[],
            };
        }
        self.resolve_call_fid(target)
            .map_or(&[], |fid| &self.function(fid).params[..])
    }

    /// Every class's constructor, as `TypeId → FunctionId`.
    ///
    /// Resolves by constructor name, so a class declaring several constructors
    /// maps to the first: a later one is named after the class and its index.
    /// Held here once so the ctor-naming convention has a single copy for
    /// `call_graph`, `may_throw` and `nofree` alike.
    pub fn ctor_fid_by_class(&self) -> HashMap<TypeId, FunctionId> {
        let constructors = self.member_by_class_name(naming::CTOR_SUFFIX);
        self.types
            .iter()
            .filter_map(|(class, def)| match def {
                HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => {
                    constructors.get(name.as_str()).map(|fid| (*class, *fid))
                }
                HirTypeDef::Struct { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Alias { .. } => None,
            })
            .collect()
    }

    /// The function named `{class}{suffix}`, by class name: `suffix` is
    /// [`naming::CTOR_SUFFIX`] or [`naming::DTOR_SUFFIX`].
    ///
    /// The index behind "resolve this member of every class": one pass over the
    /// functions instead of a scan per class, and only the functions that carry
    /// the suffix enter the map. A program holds far more functions than
    /// constructors, and every pass that follows a call builds this.
    pub fn member_by_class_name(&self, suffix: &str) -> HashMap<&str, FunctionId> {
        self.functions
            .iter()
            .filter_map(|f| Some((f.name.strip_suffix(suffix)?, f.id)))
            .collect()
    }

    /// Every trait in the closure of a **value type**'s (struct / enum) `:` list —
    /// each trait it lists plus everything those transitively `extends` (visit
    /// order, once each). Empty for a class (use
    /// [`Self::declared_trait_closure`]) or other kinds. Both value-type
    /// conformance and value→trait boxing iterate this one set.
    pub fn value_type_trait_closure(&self, id: TypeId) -> Vec<TypeId> {
        let traits = match self.type_def(id) {
            HirTypeDef::Struct { traits, .. } | HirTypeDef::Enum { traits, .. } => traits,
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => return Vec::new(),
        };

        let mut out: Vec<TypeId> = Vec::new();
        for &i in traits {
            program::collect_trait_closure(self, i, &mut out);
        }
        out
    }

    /// The `FunctionId` of inherent method `method` on a **value type**
    /// (struct / enum), matched by simple name. `None` for a class (use
    /// [`Self::resolve_class_method_fid`]) or a non-method type. The single
    /// resolver value-type conformance and the box shim build share.
    pub fn resolve_value_method_fid(&self, id: TypeId, method: &str) -> Option<FunctionId> {
        let methods = match self.type_def(id) {
            HirTypeDef::Struct { methods, .. } | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => return None,
        };
        methods.iter().copied().find(|&fid| {
            let name = &self.function(fid).name;
            let simple = name
                .rsplit_once(naming::LLVM_SEP)
                .map_or(name.as_str(), |(_, m)| m);
            simple == method
        })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, MethodId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
    use axle_hir_core::verdict::HirFunctionKind;

    use super::*;
    use crate::program::{HirFunction, HirParameter, HirTraitMethod};
    use crate::stmt::HirBlock;

    /// The lane count of the vector the store and load fixtures operate on.
    const STORE_LANES: u32 = 8;

    fn param(index: u32, name: &str, ownership: OwnershipKind) -> HirParameter {
        HirParameter {
            id: ParamId::new(index),
            name: name.to_string(),
            ownership,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn free_fn(name: &str, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            params,
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        }
    }

    fn contract(
        name: &str,
        receiver: Option<OwnershipKind>,
        params: Vec<HirParameter>,
    ) -> HirTraitMethod {
        HirTraitMethod {
            name: name.to_string(),
            receiver,
            params,
            return_type: HirType::Unit,
            throws: Vec::new(),
            span: Span::dummy(),
            has_default: false,
        }
    }

    fn trait_def(methods: Vec<HirTraitMethod>, extends: Vec<TypeId>) -> HirTypeDef {
        HirTypeDef::Trait {
            name: "Contract".to_string(),
            type_params: Vec::new(),
            methods,
            extends,
            span: Span::dummy(),
        }
    }

    fn struct_def(name: &str, traits: Vec<TypeId>, methods: Vec<FunctionId>) -> HirTypeDef {
        HirTypeDef::Struct {
            name: name.to_string(),
            fields: Vec::new(),
            traits,
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        }
    }

    fn class_def(name: &str, traits: Vec<TypeId>, methods: Vec<FunctionId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.to_string(),
            base: None,
            traits,
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn arg(id: u32) -> HirExpr {
        HirExpr::error(HirNodeId::new(id), Span::dummy(), HirType::I32)
    }

    fn call_expr(target: HirCallTarget, args: Vec<HirExpr>) -> HirCallExpr {
        HirCallExpr {
            target,
            args,
            callee_span: Span::dummy(),
            effect: Default::default(),
        }
    }

    fn ids(args: &[&HirExpr]) -> Vec<HirNodeId> {
        args.iter().map(|expr| expr.id).collect()
    }

    /// The program every test resolves against. `take(a, mut b)` is a free
    /// function. `Counter.bump(mut self, x)` is a class method. `Sink.push` and
    /// `Consume.eat` are contracts with a mutable and an owned receiver, and
    /// `Apply.run` is a contract with no receiver at all.
    struct Fixture {
        program: HirProgram,
        take: FunctionId,
        bump: FunctionId,
        counter: TypeId,
        sink: TypeId,
        apply: TypeId,
        consume: TypeId,
    }

    fn fixture() -> Fixture {
        let mut program = HirProgram::new();
        let counter = TypeId::new(0);
        let take = program.push_function(free_fn(
            "take",
            vec![
                param(0, "a", OwnershipKind::Borrowed),
                param(1, "b", OwnershipKind::Mutable),
            ],
        ));
        let bump = program.push_function(HirFunction {
            name: format!("Counter{}bump", naming::LLVM_SEP),
            kind: HirFunctionKind::Method {
                class: counter,
                self_param: ParamId::new(0),
            },
            params: vec![
                HirParameter {
                    ownership: OwnershipKind::Mutable,
                    ..HirParameter::self_param(counter, Span::dummy())
                },
                param(1, "x", OwnershipKind::Borrowed),
            ],
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let class = program.push_type(class_def("Counter", Vec::new(), vec![bump]));
        assert_eq!(class, counter);
        let sink = program.push_type(trait_def(
            vec![contract(
                "push",
                Some(OwnershipKind::Mutable),
                vec![param(0, "v", OwnershipKind::Borrowed)],
            )],
            Vec::new(),
        ));
        let apply = program.push_type(trait_def(
            vec![contract(
                "run",
                None,
                vec![param(0, "x", OwnershipKind::Mutable)],
            )],
            Vec::new(),
        ));
        let consume = program.push_type(trait_def(
            vec![contract(
                "eat",
                Some(OwnershipKind::Owned),
                vec![param(0, "v", OwnershipKind::Mutable)],
            )],
            Vec::new(),
        ));
        Fixture {
            program,
            take,
            bump,
            counter,
            sink,
            apply,
            consume,
        }
    }

    #[test]
    fn test_resolve_call_fid_of_a_function_target_is_that_function() {
        let f = fixture();
        assert_eq!(
            f.program.resolve_call_fid(&HirCallTarget::Function(f.take)),
            Some(f.take)
        );
    }

    #[test]
    fn test_resolve_call_fid_of_a_method_target_reads_the_class_method_table() {
        let f = fixture();
        let target = HirCallTarget::Method {
            class: f.counter,
            method: MethodId::new(0),
        };
        assert_eq!(f.program.resolve_call_fid(&target), Some(f.bump));
    }

    #[test]
    fn test_resolve_call_fid_of_a_method_slot_past_the_table_is_none() {
        let f = fixture();
        let target = HirCallTarget::Method {
            class: f.counter,
            method: MethodId::new(1),
        };
        assert_eq!(f.program.resolve_call_fid(&target), None);
    }

    /// A call through a contract, a constructor and an indirect call name no body,
    /// so there is no function to resolve to.
    #[test]
    fn test_resolve_call_fid_of_a_contract_constructor_or_indirect_target_is_none() {
        let f = fixture();
        let contract_call = HirCallTarget::TraitMethod {
            trait_id: f.sink,
            method_index: 0,
        };
        assert_eq!(f.program.resolve_call_fid(&contract_call), None);
        assert_eq!(
            f.program
                .resolve_call_fid(&HirCallTarget::Constructor(f.counter)),
            None
        );
        assert_eq!(
            f.program
                .resolve_call_fid(&HirCallTarget::Indirect(Box::new(arg(1)))),
            None
        );
    }

    #[test]
    fn test_callee_receiver_of_a_method_is_its_self_parameter() {
        let f = fixture();
        let target = HirCallTarget::Method {
            class: f.counter,
            method: MethodId::new(0),
        };
        let receiver = f
            .program
            .callee_receiver(&target)
            .expect("a method declares a receiver");
        assert_eq!(receiver.ownership, OwnershipKind::Mutable);
        assert_eq!(receiver.method, "Counter.bump");
    }

    #[test]
    fn test_callee_receiver_of_a_free_function_is_none() {
        let f = fixture();
        assert!(f
            .program
            .callee_receiver(&HirCallTarget::Function(f.take))
            .is_none());
    }

    #[test]
    fn test_callee_receiver_of_a_contract_call_is_the_contract_receiver() {
        let f = fixture();
        let target = HirCallTarget::TraitMethod {
            trait_id: f.sink,
            method_index: 0,
        };
        let receiver = f
            .program
            .callee_receiver(&target)
            .expect("the contract declares a receiver");
        assert_eq!(receiver.ownership, OwnershipKind::Mutable);
        assert_eq!(receiver.method, "push");
    }

    #[test]
    fn test_callee_receiver_of_a_contract_without_a_receiver_is_none() {
        let f = fixture();
        let target = HirCallTarget::TraitMethod {
            trait_id: f.apply,
            method_index: 0,
        };
        assert!(f.program.callee_receiver(&target).is_none());
    }

    #[test]
    fn test_callee_receiver_of_an_out_of_range_contract_slot_is_none() {
        let f = fixture();
        let target = HirCallTarget::TraitMethod {
            trait_id: f.sink,
            method_index: 7,
        };
        assert!(f.program.callee_receiver(&target).is_none());
    }

    /// A trait id that names a class has no contract to read, so the answer is the
    /// same as for a missing one.
    #[test]
    fn test_callee_receiver_of_a_trait_id_that_names_a_class_is_none() {
        let f = fixture();
        let target = HirCallTarget::TraitMethod {
            trait_id: f.counter,
            method_index: 0,
        };
        assert!(f.program.callee_receiver(&target).is_none());
    }

    /// A callee may write the receiver when it takes it `mut` or `own`. A borrow
    /// may not.
    #[test]
    fn test_callee_receiver_may_write_for_mutable_and_owned_only() {
        let receiver = |ownership| CalleeReceiver {
            method: "m",
            ownership,
        };
        assert!(!receiver(OwnershipKind::Borrowed).may_write());
        assert!(receiver(OwnershipKind::Mutable).may_write());
        assert!(receiver(OwnershipKind::Owned).may_write());
    }

    /// A free function's `mut` parameter is lent, and its borrowed one is not.
    #[test]
    fn test_lent_arguments_of_a_free_call_are_its_mutable_values() {
        let f = fixture();
        let invocation = call_expr(HirCallTarget::Function(f.take), vec![arg(10), arg(11)]);
        assert_eq!(
            ids(&f.program.lent_arguments(&invocation)),
            vec![HirNodeId::new(11)]
        );
    }

    /// A method's `mut self` is lent, so its receiver argument is the lent one. A
    /// borrowed value argument is not.
    #[test]
    fn test_lent_arguments_of_a_method_call_lend_a_mutable_receiver_only() {
        let f = fixture();
        let invocation = call_expr(
            HirCallTarget::Method {
                class: f.counter,
                method: MethodId::new(0),
            },
            vec![arg(20), arg(21)],
        );
        assert_eq!(
            ids(&f.program.lent_arguments(&invocation)),
            vec![HirNodeId::new(20)]
        );
    }

    /// An owned receiver is consumed rather than lent. The receiver argument must be
    /// skipped before values pair with parameters, or the receiver would be read as
    /// the mutable value.
    #[test]
    fn test_lent_arguments_of_a_consuming_receiver_skip_the_receiver_when_pairing() {
        let f = fixture();
        let invocation = call_expr(
            HirCallTarget::TraitMethod {
                trait_id: f.consume,
                method_index: 0,
            },
            vec![arg(30), arg(31)],
        );
        assert_eq!(
            ids(&f.program.lent_arguments(&invocation)),
            vec![HirNodeId::new(31)]
        );
    }

    /// A contract with no receiver takes its first argument as its first value, so
    /// a mutable value in that position is lent.
    #[test]
    fn test_lent_arguments_of_a_contract_without_a_receiver_pair_the_first_argument() {
        let f = fixture();
        let invocation = call_expr(
            HirCallTarget::TraitMethod {
                trait_id: f.apply,
                method_index: 0,
            },
            vec![arg(40)],
        );
        assert_eq!(
            ids(&f.program.lent_arguments(&invocation)),
            vec![HirNodeId::new(40)]
        );
    }

    /// A vector `store` names no body, yet it writes the buffer it is handed: the
    /// buffer argument is lent, the index and the value are not. A `load` of the
    /// same buffer lends nothing.
    #[test]
    fn test_lent_arguments_of_a_vector_store_lend_the_buffer_and_a_load_lends_none() {
        let f = fixture();
        let shape = VectorShape::new(VectorElem::F32, STORE_LANES);
        let store = call_expr(
            HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Store,
            },
            vec![arg(50), arg(51), arg(52)],
        );
        let load = call_expr(
            HirCallTarget::VectorBuiltin {
                shape,
                op: VectorOp::Load,
            },
            vec![arg(60), arg(61)],
        );
        assert_eq!(
            ids(&f.program.lent_arguments(&store)),
            vec![HirNodeId::new(50)]
        );
        assert!(f.program.lent_arguments(&load).is_empty());
    }

    /// A body lists its receiver as its first parameter and the call leads with the
    /// receiver argument. Dropping that pair leaves each value bound to its own
    /// parameter.
    #[test]
    fn test_bound_value_arguments_of_a_method_pair_each_value_with_its_parameter() {
        let f = fixture();
        let invocation = call_expr(
            HirCallTarget::Method {
                class: f.counter,
                method: MethodId::new(0),
            },
            vec![arg(50), arg(51)],
        );
        let bound: Vec<_> = f.program.bound_value_arguments(&invocation).collect();
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].0.name, "x");
        assert_eq!(bound[0].1.id, HirNodeId::new(51));
    }

    /// A contract lists no receiver, so its receiver argument is skipped before the
    /// value arguments bind to the contract's value parameters.
    #[test]
    fn test_bound_value_arguments_of_a_contract_skip_its_receiver_argument() {
        let f = fixture();
        let invocation = call_expr(
            HirCallTarget::TraitMethod {
                trait_id: f.sink,
                method_index: 0,
            },
            vec![arg(60), arg(61)],
        );
        let bound: Vec<_> = f.program.bound_value_arguments(&invocation).collect();
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].0.name, "v");
        assert_eq!(bound[0].1.id, HirNodeId::new(61));
    }

    /// A free function has no receiver to skip, so each argument binds to the
    /// parameter in its position.
    #[test]
    fn test_bound_value_arguments_of_a_free_function_bind_every_argument_in_order() {
        let f = fixture();
        let invocation = call_expr(HirCallTarget::Function(f.take), vec![arg(70), arg(71)]);
        let bound: Vec<_> = f.program.bound_value_arguments(&invocation).collect();
        assert_eq!(bound.len(), 2);
        assert_eq!(bound[0].0.name, "a");
        assert_eq!(bound[0].1.id, HirNodeId::new(70));
        assert_eq!(bound[1].0.name, "b");
        assert_eq!(bound[1].1.id, HirNodeId::new(71));
    }

    /// A method's parameter list starts with its receiver, under the spelling the
    /// receiver is recognised by.
    #[test]
    fn test_callee_params_of_a_method_list_the_receiver_first() {
        let f = fixture();
        let params = f.program.callee_params(&HirCallTarget::Method {
            class: f.counter,
            method: MethodId::new(0),
        });
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].name, naming::SELF_PARAM_NAME);
    }

    /// A contract slot past its table and a target that names no body have no
    /// parameters to pair with arguments.
    #[test]
    fn test_callee_params_of_an_out_of_range_contract_slot_or_a_constructor_are_empty() {
        let f = fixture();
        assert!(f
            .program
            .callee_params(&HirCallTarget::TraitMethod {
                trait_id: f.sink,
                method_index: 7,
            })
            .is_empty());
        assert!(f
            .program
            .callee_params(&HirCallTarget::Constructor(f.counter))
            .is_empty());
    }

    /// One constructor per class, found by the class's name. A class without a
    /// constructor and a struct with one are both left out.
    #[test]
    fn test_ctor_fid_by_class_maps_a_class_to_its_constructor_only() {
        let mut program = HirProgram::new();
        let ctor = program.push_function(free_fn(&naming::ctor_of("Box"), Vec::new()));
        program.push_function(free_fn(&naming::ctor_of("Point"), Vec::new()));
        let boxed = program.push_type(class_def("Box", Vec::new(), Vec::new()));
        let bare = program.push_type(class_def("Bare", Vec::new(), Vec::new()));
        let point = program.push_type(struct_def("Point", Vec::new(), Vec::new()));
        let map = program.ctor_fid_by_class();
        assert_eq!(map.get(&boxed), Some(&ctor));
        assert!(!map.contains_key(&bare));
        assert!(!map.contains_key(&point));
        assert_eq!(map.len(), 1);
    }

    /// An exception is constructed under the same naming rule as a class.
    #[test]
    fn test_ctor_fid_by_class_maps_an_exception_by_its_constructor_name() {
        let mut program = HirProgram::new();
        let ctor = program.push_function(free_fn(&naming::ctor_of("Oops"), Vec::new()));
        let oops = program.push_type(HirTypeDef::Exception {
            name: "Oops".to_string(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            span: Span::dummy(),
        });
        assert_eq!(program.ctor_fid_by_class().get(&oops), Some(&ctor));
    }

    /// A member is found under its class's name, the module it is written in
    /// included, and each suffix lists its own members alone.
    #[test]
    fn test_member_by_class_name_lists_only_the_members_with_the_suffix() {
        const QUALIFIED: &str = "geometry::Box";
        let mut program = HirProgram::new();
        let ctor = program.push_function(free_fn(&naming::ctor_of(QUALIFIED), Vec::new()));
        let dtor = program.push_function(free_fn(&naming::dtor_of(QUALIFIED), Vec::new()));
        program.push_function(free_fn("take", Vec::new()));

        let constructors = program.member_by_class_name(naming::CTOR_SUFFIX);
        assert_eq!(constructors, HashMap::from([(QUALIFIED, ctor)]));
        let destructors = program.member_by_class_name(naming::DTOR_SUFFIX);
        assert_eq!(destructors, HashMap::from([(QUALIFIED, dtor)]));
    }

    /// A second constructor carries its index in the class part, so it is not
    /// taken for the class's first one.
    #[test]
    fn test_member_by_class_name_keeps_an_overloaded_constructor_apart() {
        let mut program = HirProgram::new();
        let first = program.push_function(free_fn(&naming::ctor_of_indexed("Box", 0), Vec::new()));
        program.push_function(free_fn(&naming::ctor_of_indexed("Box", 1), Vec::new()));
        let boxed = program.push_type(class_def("Box", Vec::new(), Vec::new()));
        assert_eq!(program.ctor_fid_by_class(), HashMap::from([(boxed, first)]));
    }

    /// Two traits both extending a third list the third once: the closure is a set
    /// of traits, not a list of paths through them.
    #[test]
    fn test_value_type_trait_closure_lists_each_trait_once_across_a_diamond() {
        let mut program = HirProgram::new();
        let base = program.push_type(trait_def(Vec::new(), Vec::new()));
        let left = program.push_type(trait_def(Vec::new(), vec![base]));
        let right = program.push_type(trait_def(Vec::new(), vec![base]));
        let value = program.push_type(struct_def("Pair", vec![left, right], Vec::new()));
        let closure = program.value_type_trait_closure(value);
        assert_eq!(closure.len(), 3);
        for trait_id in [left, right, base] {
            assert!(closure.contains(&trait_id));
        }
    }

    /// A class's traits are not a value type's closure. The class answers through
    /// its own conformance path, so this one is empty.
    #[test]
    fn test_value_type_trait_closure_of_a_class_is_empty() {
        let mut program = HirProgram::new();
        let contract_id = program.push_type(trait_def(Vec::new(), Vec::new()));
        let class = program.push_type(class_def("Box", vec![contract_id], Vec::new()));
        assert!(program.value_type_trait_closure(class).is_empty());
    }

    /// A value method is found by its simple name, the part after the separator in
    /// its qualified spelling.
    #[test]
    fn test_resolve_value_method_fid_matches_the_simple_name_after_the_separator() {
        let mut program = HirProgram::new();
        let len = program.push_function(free_fn(&format!("Pt{}len", naming::LLVM_SEP), Vec::new()));
        let pt = program.push_type(struct_def("Pt", Vec::new(), vec![len]));
        assert_eq!(program.resolve_value_method_fid(pt, "len"), Some(len));
    }

    /// A name with no separator is its own simple name.
    #[test]
    fn test_resolve_value_method_fid_matches_an_unqualified_name_whole() {
        let mut program = HirProgram::new();
        let area = program.push_function(free_fn("area", Vec::new()));
        let pt = program.push_type(struct_def("Pt", Vec::new(), vec![area]));
        assert_eq!(program.resolve_value_method_fid(pt, "area"), Some(area));
    }

    /// The qualified spelling is not a simple name, and a class is not a value type,
    /// so both are refused.
    #[test]
    fn test_resolve_value_method_fid_refuses_a_qualified_spelling_and_a_class() {
        let mut program = HirProgram::new();
        let len = program.push_function(free_fn("Pt.len", Vec::new()));
        let pt = program.push_type(struct_def("Pt", Vec::new(), vec![len]));
        let class = program.push_type(class_def("Box", Vec::new(), Vec::new()));
        assert_eq!(program.resolve_value_method_fid(pt, "Pt.len"), None);
        assert_eq!(program.resolve_value_method_fid(class, "len"), None);
    }
}
