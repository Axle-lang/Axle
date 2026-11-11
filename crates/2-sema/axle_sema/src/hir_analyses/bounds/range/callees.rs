//! Which function a call names, and what that function's published return
//! summary promises its caller.
//!
//! Role: the one place the interpretation turns a [`HirCallTarget`] into the
//! callee whose summary applies, so the `Call` arm of `eval`, the widening ladder
//! and the summary producer cannot resolve a call three different ways.
//!
//! Entry invariant: built from a program *between* two interpretations — the
//! interpretation holds the function bodies mutably, so the method table is
//! copied out beforehand. Exit invariant: a target resolves only when it names
//! exactly one body. Dispatch on a class is static, so a `Method` target is one
//! `(class, method)` slot and one [`FunctionId`]; a `TraitMethod`, an `Indirect`
//! callee and every other target select their body at run time or name none, and
//! read as no callee — the caller sees ⊤ for them.

use std::collections::HashMap;
use std::rc::Rc;

use axle_hir::{FunctionId, HirCallTarget, HirProgram, HirReturnBound, MethodId, TypeId};

use axle_sema_kernel::interval::Interval;

/// The function each `(class, method)` slot of the program runs.
type MethodTable = HashMap<(TypeId, MethodId), FunctionId>;

/// The published return summaries, with the table that resolves a method call to
/// the function a summary is keyed by.
///
/// Cloned once per interpreted body, so the table is shared rather than copied.
#[derive(Clone, Default)]
pub(crate) struct CalleeSummaries {
    bounds: HashMap<FunctionId, HirReturnBound>,
    methods: Rc<MethodTable>,
}

impl CalleeSummaries {
    /// The summaries `program` carries so far and its method table.
    pub(crate) fn of(program: &HirProgram) -> Self {
        Self {
            bounds: program.fn_return_bounds.clone(),
            methods: Rc::new(program.method_functions().collect()),
        }
    }

    /// `true` when no function carries a summary yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.bounds.is_empty()
    }

    /// The summary of the one function `target` names, or `None` when it names
    /// none or the function has not been summarised.
    pub(crate) fn summary_of(&self, target: &HirCallTarget) -> Option<HirReturnBound> {
        self.summary_of_function(self.callee_of(target)?)
    }

    /// The one function `target` names — the resolution every reader of a
    /// summary shares, so a call is never resolved two ways.
    fn callee_of(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.methods.get(&(class, method)).copied())
    }

    /// The summary `function` carries, or `None` when it has none yet.
    pub(in crate::hir_analyses) fn summary_of_function(
        &self,
        function: FunctionId,
    ) -> Option<HirReturnBound> {
        self.bounds.get(&function).copied()
    }

    /// These summaries cut down to the ones `callees` carry, over the same method
    /// table. A body interpreted under the result can read no summary outside
    /// `callees`, so what it derives is a function of the body and of
    /// `callees`' summaries alone.
    pub(in crate::hir_analyses) fn restricted_to(&self, callees: &[FunctionId]) -> Self {
        Self {
            bounds: callees
                .iter()
                .filter_map(|callee| Some((*callee, self.summary_of_function(*callee)?)))
                .collect(),
            methods: Rc::clone(&self.methods),
        }
    }

    /// Whether `other` carries the same summaries — the method table is shared
    /// by construction, so only the bounds are compared.
    pub(in crate::hir_analyses) fn carries_same_summaries(&self, other: &Self) -> bool {
        self.bounds == other.bounds
    }

    /// What a call to `target` returns, given that every integer argument at the
    /// site sits inside the summary's premise — ⊤ when no summary applies, or when
    /// the arguments do not establish the premise.
    ///
    /// The premise is checked *here*, against the intervals the site actually
    /// proved, so a summary can never be read under weaker assumptions than the
    /// ones it was derived under. The receiver of a method is no integer argument
    /// and takes no part in it.
    pub(crate) fn return_range(&self, target: &HirCallTarget, int_args: &[Interval]) -> Interval {
        let Some(bound) = self.summary_of(target) else {
            return Interval::top();
        };
        if int_args.iter().all(|iv| iv.le(bound.premise)) {
            bound.result
        } else {
            Interval::top()
        }
    }

    /// The summaries `bounds` over the method slots `methods`, for a test that
    /// builds no program.
    #[cfg(test)]
    pub(crate) fn with(
        bounds: impl IntoIterator<Item = (FunctionId, HirReturnBound)>,
        methods: impl IntoIterator<Item = ((TypeId, MethodId), FunctionId)>,
    ) -> Self {
        Self {
            bounds: bounds.into_iter().collect(),
            methods: Rc::new(methods.into_iter().collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{BuiltinId, HirExpr, HirNodeId, HirType};

    use super::*;

    const CLASS_A: TypeId = TypeId(40);
    const CLASS_B: TypeId = TypeId(41);
    const SLOT: MethodId = MethodId(0);
    const FN_A: FunctionId = FunctionId(7);
    const FN_B: FunctionId = FunctionId(8);

    fn method(class: TypeId) -> HirCallTarget {
        HirCallTarget::Method {
            class,
            method: SLOT,
        }
    }

    fn bound(premise: Interval, result: Interval) -> HirReturnBound {
        HirReturnBound { premise, result }
    }

    /// Two classes whose slot 0 is the same-named method, each with its own
    /// function and its own summary.
    fn two_classes() -> CalleeSummaries {
        CalleeSummaries::with(
            [
                (FN_A, bound(Interval::range(0, 16), Interval::range(0, 3))),
                (FN_B, bound(Interval::top(), Interval::range(-9, 9))),
            ],
            [((CLASS_A, SLOT), FN_A), ((CLASS_B, SLOT), FN_B)],
        )
    }

    #[test]
    fn test_return_range_method_resolves_to_its_own_summary() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(&method(CLASS_A), &[Interval::range(0, 16)]),
            Interval::range(0, 3)
        );
    }

    #[test]
    fn test_return_range_same_named_method_of_another_class_keeps_its_own_summary() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(&method(CLASS_B), &[Interval::range(0, 16)]),
            Interval::range(-9, 9),
            "class B's slot 0 must not read class A's summary"
        );
    }

    #[test]
    fn test_return_range_slot_outside_the_table_is_top() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(&method(TypeId(99)), &[Interval::constant(0)]),
            Interval::top()
        );
    }

    #[test]
    fn test_return_range_summarised_function_without_a_method_slot_is_top() {
        let callees =
            CalleeSummaries::with([(FN_A, bound(Interval::top(), Interval::range(0, 3)))], []);
        assert_eq!(
            callees.return_range(&method(CLASS_A), &[]),
            Interval::top(),
            "a method the table does not name has no body to take a summary from"
        );
    }

    #[test]
    fn test_return_range_premise_is_inclusive_at_both_edges() {
        let callees = two_classes();
        let at = |n: i128| callees.return_range(&method(CLASS_A), &[Interval::constant(n)]);
        assert_eq!(at(-1), Interval::top());
        assert_eq!(at(0), Interval::range(0, 3));
        assert_eq!(at(1), Interval::range(0, 3));
        assert_eq!(at(16), Interval::range(0, 3));
        assert_eq!(at(17), Interval::top());
    }

    #[test]
    fn test_return_range_one_argument_outside_the_premise_refuses_the_summary() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(
                &method(CLASS_A),
                &[Interval::constant(4), Interval::constant(17)]
            ),
            Interval::top()
        );
    }

    #[test]
    fn test_return_range_unbounded_argument_refuses_a_bounded_premise() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(&method(CLASS_A), &[Interval::top()]),
            Interval::top()
        );
    }

    #[test]
    fn test_return_range_function_target_reads_the_same_table() {
        let callees = two_classes();
        assert_eq!(
            callees.return_range(&HirCallTarget::Function(FN_A), &[Interval::constant(5)]),
            Interval::range(0, 3)
        );
    }

    /// The targets that choose a body at run time, or name none, must read as ⊤
    /// even when a summary sits under a function id they could be confused with.
    #[test]
    fn test_return_range_target_without_one_static_body_is_top() {
        let callees = two_classes();
        let indirect = HirCallTarget::Indirect(Box::new(HirExpr::new(
            HirNodeId::FIRST,
            Span::dummy(),
            HirType::I32,
            axle_hir::HirExprKind::FnValue(FN_A),
        )));
        let targets = [
            HirCallTarget::TraitMethod {
                trait_id: CLASS_A,
                method_index: 0,
            },
            indirect,
            HirCallTarget::Constructor(CLASS_A),
            HirCallTarget::Builtin(BuiltinId::new(0)),
        ];
        for target in targets {
            assert_eq!(
                callees.return_range(&target, &[Interval::constant(1)]),
                Interval::top(),
                "{}",
                target.describe()
            );
        }
    }

    #[test]
    fn test_summary_of_an_empty_table_is_none() {
        let callees = CalleeSummaries::default();
        assert!(callees.is_empty());
        assert!(callees.summary_of(&method(CLASS_A)).is_none());
    }
}
