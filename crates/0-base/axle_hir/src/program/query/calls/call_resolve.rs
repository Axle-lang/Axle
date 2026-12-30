//! What the callee of a call is, and what it declares: the function a target
//! names, its receiver, the parameter each argument is bound to, and the
//! arguments it may write.
//!
//! A callee has two shapes, a body and a trait contract, which disagree on where
//! the receiver is listed. [`Callee`] is where they are told apart, so every
//! question below is asked once for both.

use axle_common::OwnershipKind;
use axle_hir_core::ids::FunctionId;

use crate::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use crate::program::{HirFunction, HirParameter, HirProgram, HirTraitMethod};

/// The receiver a call's callee declares.
#[derive(Debug, Clone, Copy)]
pub struct CalleeReceiver<'a> {
    /// The callee's method name, as a diagnostic names it.
    pub method: &'a str,
    /// How the callee takes its receiver.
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

/// The declaration a call is checked against.
#[derive(Clone, Copy)]
enum Callee<'a> {
    /// A function, whose parameters start with its receiver if it has one.
    Body(&'a HirFunction),
    /// A trait method, whose receiver is held beside its parameters.
    Contract(&'a HirTraitMethod),
}

impl<'a> Callee<'a> {
    /// The receiver it declares, `None` for a static or a free function.
    fn receiver(self) -> Option<CalleeReceiver<'a>> {
        match self {
            Callee::Body(function) => {
                let id = function.receiver_param()?;
                let receiver = function.params.iter().find(|param| param.id == id)?;
                Some(CalleeReceiver {
                    method: &function.name,
                    ownership: receiver.ownership,
                })
            }
            Callee::Contract(method) => method.receiver.map(|ownership| CalleeReceiver {
                method: &method.name,
                ownership,
            }),
        }
    }

    /// The parameters it lists.
    fn params(self) -> &'a [HirParameter] {
        match self {
            Callee::Body(function) => &function.params,
            Callee::Contract(method) => &method.params,
        }
    }

    /// How many leading arguments of a call have no parameter in
    /// [`Self::params`]: a call always leads with the receiver, and a contract
    /// does not list it.
    fn unlisted_arguments(self) -> usize {
        match self {
            Callee::Body(_) => 0,
            Callee::Contract(method) => usize::from(method.receiver.is_some()),
        }
    }

    /// Each value among `arguments` beside the parameter it is bound to.
    fn bind_values(
        self,
        arguments: &'a [HirExpr],
    ) -> impl Iterator<Item = (&'a HirParameter, &'a HirExpr)> + 'a {
        let listed = arguments.iter().skip(self.unlisted_arguments());
        let listed_receiver = match self {
            Callee::Body(function) => function.receiver_param(),
            Callee::Contract(_) => None,
        };

        self.params()
            .iter()
            .zip(listed)
            .filter(move |(param, _)| Some(param.id) != listed_receiver)
    }
}

impl HirProgram {
    /// The function `target` names: a free function, or the method a class holds
    /// at that slot. `None` for a target that names no single body
    /// ([`HirCallTarget::named_function`]).
    ///
    /// A constructor is one of those: its call names the class, and
    /// [`HirExpr::allocation_ctor_fid`] names the body.
    pub fn resolve_call_fid(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.resolve_method(class, method).map(|f| f.id))
    }

    /// The argument `value` is, when it is a call to a body that only gives one back
    /// ([`HirFunction::parameter_given_back`]). `own p` over a struct is such a call.
    pub fn argument_given_back_by<'e>(&self, value: &'e HirExpr) -> Option<&'e HirExpr> {
        let HirExprKind::Call(call) = &value.kind else {
            return None;
        };
        let callee = self.resolve_call_fid(&call.target)?;
        let place = self.function(callee).parameter_given_back()?;
        call.args.get(place)
    }

    /// The declaration a call to `target` is checked against: the contract for a
    /// call through a trait, the body otherwise.
    fn callee(&self, target: &HirCallTarget) -> Option<Callee<'_>> {
        if let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        {
            return self
                .trait_method_at(*trait_id, *method_index)
                .map(Callee::Contract);
        }

        self.resolve_call_fid(target)
            .map(|fid| Callee::Body(self.function(fid)))
    }

    /// The receiver a call's callee declares, `None` when it has none.
    ///
    /// The one answer to "may this call write its receiver", shared by the
    /// checks, the slot analysis and the editor lint.
    pub fn callee_receiver(&self, target: &HirCallTarget) -> Option<CalleeReceiver<'_>> {
        self.callee(target)?.receiver()
    }

    /// Each value argument of `call` beside the parameter it is bound to, the
    /// receiver left out. Empty for a callee that declares no parameters here
    /// (a builtin, a constructor, an indirect call).
    pub fn bound_value_arguments<'a>(
        &'a self,
        call: &'a HirCallExpr,
    ) -> impl Iterator<Item = (&'a HirParameter, &'a HirExpr)> + 'a {
        self.callee(&call.target)
            .into_iter()
            .flat_map(|callee| callee.bind_values(&call.args))
    }

    /// The arguments of `call` that its callee may write and hands back: a `mut`
    /// receiver, each `mut` value, and the buffer a vector store writes
    /// ([`HirCallExpr::written_argument`]).
    pub fn lent_arguments<'a>(&'a self, call: &'a HirCallExpr) -> Vec<&'a HirExpr> {
        let receiver = match self.callee_receiver(&call.target) {
            Some(receiver) if receiver.ownership == OwnershipKind::Mutable => call.args.first(),
            Some(_) | None => None,
        };

        let values = self
            .bound_value_arguments(call)
            .filter(|(param, _)| param.ownership == OwnershipKind::Mutable)
            .map(|(_, argument)| argument);

        receiver
            .into_iter()
            .chain(values)
            .chain(call.written_argument())
            .collect()
    }

    /// The values handed to the constructor `ctor` that it may write, by a `new`
    /// or by a `super(…)`.
    ///
    /// Neither lists the receiver: the object is being made, so `arguments` start
    /// at the constructor's first value parameter.
    pub fn arguments_lent_to_constructor<'a>(
        &'a self,
        ctor: FunctionId,
        arguments: &'a [HirExpr],
    ) -> Vec<&'a HirExpr> {
        let ctor = self.function(ctor);
        let receiver = ctor.receiver_param();

        ctor.params
            .iter()
            .filter(|param| Some(param.id) != receiver)
            .zip(arguments)
            .filter(|(param, _)| param.ownership == OwnershipKind::Mutable)
            .map(|(_, argument)| argument)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, MethodId, ParamId, TypeId};
    use axle_hir_core::naming;
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};
    use axle_hir_core::verdict::HirFunctionKind;

    use super::*;
    use crate::program::{DeclaredKind, HirTypeDef};
    use crate::stmt::HirBlock;

    /// The lane count of the vector the store and load fixtures operate on.
    const STORE_LANES: u32 = 8;

    /// A slot no fixture type declares.
    const MISSING_SLOT: u32 = 7;

    fn param(index: u32, name: &str, ownership: OwnershipKind) -> HirParameter {
        HirParameter {
            id: ParamId::new(index),
            name: name.to_string(),
            ownership,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// A trait whose one method is `name`.
    fn trait_of_one(
        name: &str,
        receiver: Option<OwnershipKind>,
        value: HirParameter,
    ) -> HirTypeDef {
        HirTypeDef::Trait {
            name: "Contract".to_string(),
            type_params: Vec::new(),
            methods: vec![HirTraitMethod {
                name: name.to_string(),
                receiver,
                params: vec![value],
                return_type: HirType::Unit,
                throws: Vec::new(),
                span: Span::dummy(),
                has_default: false,
            }],
            extends: Vec::new(),
            span: Span::dummy(),
        }
    }

    /// A call whose arguments are numbered from zero.
    fn call(target: HirCallTarget, arguments: u32) -> HirCallExpr {
        HirCallExpr {
            target,
            args: (0..arguments).map(argument).collect(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }
    }

    fn argument(index: u32) -> HirExpr {
        HirExpr::error(HirNodeId::new(index), Span::dummy(), HirType::I32)
    }

    fn method(class: TypeId, slot: u32) -> HirCallTarget {
        HirCallTarget::Method {
            class,
            method: MethodId::new(slot),
        }
    }

    fn through(trait_id: TypeId, slot: u32) -> HirCallTarget {
        HirCallTarget::TraitMethod {
            trait_id,
            method_index: TraitMethodIndex::new(slot),
        }
    }

    fn vector(op: VectorOp) -> HirCallTarget {
        HirCallTarget::VectorBuiltin {
            shape: VectorShape::new(VectorElem::F32, STORE_LANES),
            op,
        }
    }

    /// The program every test asks.
    struct Fixture {
        program: HirProgram,
        /// `take(a, mut b)`.
        take: FunctionId,
        /// `Counter.bump(mut self, x)`.
        bump: FunctionId,
        counter: TypeId,
        /// `push(mut self, v)`.
        sink: TypeId,
        /// `run(mut x)`, a contract with no receiver.
        apply: TypeId,
        /// `eat(own self, mut v)`.
        consume: TypeId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut program = HirProgram::new();
            let counter = TypeId::new(0);

            let take = program.push_function(HirFunction {
                name: "take".to_string(),
                params: vec![
                    param(0, "a", OwnershipKind::Borrowed),
                    param(1, "b", OwnershipKind::Mutable),
                ],
                body: HirBlock::empty(Span::dummy()),
                ..Default::default()
            });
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

            let mut class = HirTypeDef::reserved(DeclaredKind::Class, "Counter", Span::dummy());
            if let HirTypeDef::Class { methods, .. } = &mut class {
                methods.push(bump);
            }
            assert_eq!(program.push_type(class), counter);

            let sink = program.push_type(trait_of_one(
                "push",
                Some(OwnershipKind::Mutable),
                param(0, "v", OwnershipKind::Borrowed),
            ));
            let apply = program.push_type(trait_of_one(
                "run",
                None,
                param(0, "x", OwnershipKind::Mutable),
            ));
            let consume = program.push_type(trait_of_one(
                "eat",
                Some(OwnershipKind::Owned),
                param(0, "v", OwnershipKind::Mutable),
            ));

            Self {
                program,
                take,
                bump,
                counter,
                sink,
                apply,
                consume,
            }
        }

        /// The name and rung of the receiver `target` declares.
        fn receiver(&self, target: HirCallTarget) -> Option<(&str, OwnershipKind)> {
            self.program
                .callee_receiver(&target)
                .map(|receiver| (receiver.method, receiver.ownership))
        }

        /// The numbers of the arguments a call to `target` lends.
        fn lent(&self, target: HirCallTarget, arguments: u32) -> Vec<u32> {
            self.program
                .lent_arguments(&call(target, arguments))
                .into_iter()
                .map(|argument| u32::from(argument.id))
                .collect()
        }

        /// Each bound parameter's name beside the number of its argument.
        fn bound(&self, target: HirCallTarget, arguments: u32) -> Vec<(String, u32)> {
            self.program
                .bound_value_arguments(&call(target, arguments))
                .map(|(param, argument)| (param.name.clone(), u32::from(argument.id)))
                .collect()
        }
    }

    #[test]
    fn test_resolve_call_fid_of_a_function_target_is_that_function() {
        let f = Fixture::new();
        let target = HirCallTarget::Function(f.take);
        assert_eq!(f.program.resolve_call_fid(&target), Some(f.take));
    }

    #[test]
    fn test_resolve_call_fid_of_a_method_target_reads_the_class_method_table() {
        let f = Fixture::new();
        let bump = method(f.counter, 0);
        assert_eq!(f.program.resolve_call_fid(&bump), Some(f.bump));

        let missing = method(f.counter, MISSING_SLOT);
        assert_eq!(f.program.resolve_call_fid(&missing), None);
    }

    /// An exception carries a method table too: a walk that resolved a class's
    /// calls alone would miss the ones made on it.
    #[test]
    fn test_resolve_call_fid_of_an_exception_method_reads_its_method_table() {
        let mut f = Fixture::new();
        let mut boom = HirTypeDef::reserved(DeclaredKind::Exception, "Boom", Span::dummy());
        if let HirTypeDef::Exception { methods, .. } = &mut boom {
            methods.push(f.take);
        }
        let boom = f.program.push_type(boom);
        assert_eq!(f.program.resolve_call_fid(&method(boom, 0)), Some(f.take));
    }

    /// A call through a contract, a constructor and an indirect call name no
    /// body.
    #[test]
    fn test_resolve_call_fid_of_a_target_that_names_no_body_is_none() {
        let f = Fixture::new();
        for target in [
            through(f.sink, 0),
            HirCallTarget::Constructor(f.counter),
            HirCallTarget::Indirect(Box::new(argument(0))),
        ] {
            assert_eq!(f.program.resolve_call_fid(&target), None);
        }
    }

    #[test]
    fn test_callee_receiver_of_a_method_is_its_self_parameter() {
        let f = Fixture::new();
        assert_eq!(
            f.receiver(method(f.counter, 0)),
            Some(("Counter.bump", OwnershipKind::Mutable))
        );
    }

    #[test]
    fn test_callee_receiver_of_a_contract_call_is_the_contract_receiver() {
        let f = Fixture::new();
        assert_eq!(
            f.receiver(through(f.sink, 0)),
            Some(("push", OwnershipKind::Mutable))
        );
    }

    #[test]
    fn test_callee_receiver_of_a_callee_without_a_receiver_is_none() {
        let f = Fixture::new();
        assert_eq!(f.receiver(HirCallTarget::Function(f.take)), None);
        assert_eq!(f.receiver(through(f.apply, 0)), None);
    }

    /// A slot past the contract's methods and an id that names a class have no
    /// contract to read.
    #[test]
    fn test_callee_receiver_of_a_missing_contract_is_none() {
        let f = Fixture::new();
        assert_eq!(f.receiver(through(f.sink, MISSING_SLOT)), None);
        assert_eq!(f.receiver(through(f.counter, 0)), None);
    }

    #[test]
    fn test_callee_receiver_may_write_for_mutable_and_owned_only() {
        let may_write = |ownership| {
            CalleeReceiver {
                method: "m",
                ownership,
            }
            .may_write()
        };
        assert!(!may_write(OwnershipKind::Borrowed));
        assert!(may_write(OwnershipKind::Mutable));
        assert!(may_write(OwnershipKind::Owned));
    }

    #[test]
    fn test_lent_arguments_of_a_free_call_are_its_mutable_values() {
        let f = Fixture::new();
        assert_eq!(f.lent(HirCallTarget::Function(f.take), 2), [1]);
    }

    #[test]
    fn test_lent_arguments_of_a_method_call_lend_a_mutable_receiver_only() {
        let f = Fixture::new();
        assert_eq!(f.lent(method(f.counter, 0), 2), [0]);
    }

    /// An owned receiver is given away, not lent, and the value after it is still
    /// bound to its own parameter.
    #[test]
    fn test_lent_arguments_of_a_consuming_receiver_are_the_mutable_values() {
        let f = Fixture::new();
        assert_eq!(f.lent(through(f.consume, 0), 2), [1]);
    }

    #[test]
    fn test_lent_arguments_of_a_contract_without_a_receiver_start_at_the_first() {
        let f = Fixture::new();
        assert_eq!(f.lent(through(f.apply, 0), 1), [0]);
    }

    /// A vector store names no body, yet it writes the buffer it is handed.
    #[test]
    fn test_lent_arguments_of_a_vector_store_lend_the_buffer_and_a_load_lends_none() {
        let f = Fixture::new();
        assert_eq!(f.lent(vector(VectorOp::Store), 3), [0]);
        assert!(f.lent(vector(VectorOp::Load), 2).is_empty());
    }

    /// The numbers of the two arguments lent by a construction of `ctor`.
    fn lent_to_constructor(ctor: HirFunction) -> Vec<u32> {
        let mut program = HirProgram::new();
        let ctor = program.push_function(ctor);
        let HirCallExpr { args, .. } = call(HirCallTarget::Function(ctor), 2);

        program
            .arguments_lent_to_constructor(ctor, &args)
            .into_iter()
            .map(|argument| u32::from(argument.id))
            .collect()
    }

    /// The receiver is listed first and handed by nobody: read as the first
    /// argument, it would shift every other one.
    #[test]
    fn test_arguments_lent_to_constructor_start_after_its_receiver() {
        let ctor = HirFunction {
            kind: HirFunctionKind::Constructor {
                class: TypeId::new(1),
                self_param: ParamId::new(0),
            },
            params: vec![
                param(0, naming::SELF_PARAM_NAME, OwnershipKind::Mutable),
                param(1, "read", OwnershipKind::Borrowed),
                param(2, "written", OwnershipKind::Mutable),
            ],
            ..Default::default()
        };
        assert_eq!(lent_to_constructor(ctor), [1]);
    }

    /// An `own` argument is given away: whatever the constructor does to it, the
    /// caller has nothing left to see written.
    #[test]
    fn test_arguments_lent_to_constructor_leave_out_what_it_takes() {
        let ctor = HirFunction {
            params: vec![
                param(0, "taken", OwnershipKind::Owned),
                param(1, "read", OwnershipKind::Borrowed),
            ],
            ..Default::default()
        };
        assert!(lent_to_constructor(ctor).is_empty());
    }

    /// A body and a contract list the receiver differently, and both bind the
    /// value after it to the value parameter.
    #[test]
    fn test_bound_value_arguments_leave_the_receiver_out_of_a_body_and_a_contract() {
        let f = Fixture::new();
        assert_eq!(f.bound(method(f.counter, 0), 2), [("x".to_string(), 1)]);
        assert_eq!(f.bound(through(f.sink, 0), 2), [("v".to_string(), 1)]);
    }

    #[test]
    fn test_bound_value_arguments_of_a_free_function_bind_every_argument_in_order() {
        let f = Fixture::new();
        assert_eq!(
            f.bound(HirCallTarget::Function(f.take), 2),
            [("a".to_string(), 0), ("b".to_string(), 1)]
        );
    }

    #[test]
    fn test_bound_value_arguments_of_a_target_that_declares_nothing_are_empty() {
        let f = Fixture::new();
        assert!(f.bound(through(f.sink, MISSING_SLOT), 2).is_empty());
        assert!(f.bound(HirCallTarget::Constructor(f.counter), 2).is_empty());
    }
}
