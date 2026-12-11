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

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::verdict::FieldSlot;
use axle_interval::Interval;

use axle_hir::expr::HirCallTarget;
use axle_hir::program::{HirProgram, HirReturnBound};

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
    /// The window each function's signature declares for its result. Every
    /// `return` stores through the window check, so a call to the function yields
    /// a value inside it whatever any summary says.
    return_windows: Rc<HashMap<FunctionId, Interval>>,
    /// The window each bounded field declares, by the slot a field read names.
    /// Like a result window it is a premise: every store into the slot — a
    /// literal, an assignment, a constructor argument — passes the store check,
    /// and a bounded field of an `extern "C"` record is refused, so no store this
    /// program can see leaves the window. A store through a raw address is the
    /// one channel the check does not see.
    ///
    /// Only a window that contains `0` is recorded. A field starts zero-filled —
    /// a class no constructor assigns it, a struct left default — and that
    /// implicit store passes no check, so a window excluding `0` is not a promise
    /// about every read of the slot.
    field_windows: Rc<HashMap<FieldSlot, Interval>>,
}

impl CalleeSummaries {
    /// The summaries `program` carries so far, its method table and the result
    /// windows its signatures declare.
    pub(crate) fn of(program: &HirProgram) -> Self {
        Self {
            bounds: program.fn_return_bounds.clone(),
            ..Self::declared_windows_of(program)
        }
    }

    /// No summary, only what the signatures declare: the method table that
    /// resolves a call, and the result window of each function that has one.
    /// What a body proven under this reads is independent of every optional
    /// analysis.
    pub(crate) fn declared_windows_of(program: &HirProgram) -> Self {
        let return_windows = program
            .functions
            .iter()
            .filter_map(|f| {
                let window = f.return_type.declared_window()?.window()?;
                Some((f.id, window.interval()))
            })
            .collect();
        let field_windows = program
            .types
            .iter()
            .flat_map(|(origin, def)| {
                (0..def.declared_fields().len()).filter_map(move |slot| {
                    let index = u32::try_from(slot).ok()?;
                    let window = program.field_window(*origin, index)?.window()?;
                    Self::field_premise(
                        FieldSlot {
                            origin: *origin,
                            index,
                        },
                        window.interval(),
                    )
                })
            })
            .collect();
        Self {
            bounds: HashMap::new(),
            methods: Rc::new(program.method_functions().collect()),
            return_windows: Rc::new(return_windows),
            field_windows: Rc::new(field_windows),
        }
    }

    /// `window` as the premise of `slot`, or `None` when it excludes `0`: the
    /// zero state of a field is an implicit store that passes no window check.
    fn field_premise(slot: FieldSlot, window: Interval) -> Option<(FieldSlot, Interval)> {
        match window.excludes_zero() {
            true => None,
            false => Some((slot, window)),
        }
    }

    /// The window the field `index` of `origin` declares and every read of it
    /// holds, `None` for a field with none or one that excludes `0`.
    pub(crate) fn field_window(&self, origin: TypeId, index: u32) -> Option<Interval> {
        self.field_windows
            .get(&FieldSlot { origin, index })
            .copied()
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
            return_windows: Rc::clone(&self.return_windows),
            field_windows: Rc::clone(&self.field_windows),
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
    ///
    /// Met with the window the callee's signature declares for its result: that
    /// one holds without a premise.
    pub(crate) fn return_range(&self, target: &HirCallTarget, int_args: &[Interval]) -> Interval {
        let declared = self.declared_result(target);
        match self.summary_of(target) {
            Some(bound) if int_args.iter().all(|iv| iv.le(bound.premise)) => {
                bound.result.meet(declared)
            }
            Some(_) | None => declared,
        }
    }

    /// The result window of the one function `target` names, ⊤ when it names none
    /// or the function declares no window.
    fn declared_result(&self, target: &HirCallTarget) -> Interval {
        self.callee_of(target)
            .and_then(|function| self.return_windows.get(&function).copied())
            .unwrap_or(Interval::top())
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
            return_windows: Rc::default(),
            field_windows: Rc::default(),
        }
    }

    /// These summaries with `windows` as the declared field windows, for a test
    /// that builds no program.
    #[cfg(test)]
    pub(crate) fn with_field_windows(
        self,
        windows: impl IntoIterator<Item = (FieldSlot, Interval)>,
    ) -> Self {
        Self {
            field_windows: Rc::new(
                windows
                    .into_iter()
                    .filter_map(|(slot, window)| Self::field_premise(slot, window))
                    .collect(),
            ),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExpr;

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
            axle_hir::expr::HirExprKind::FnValue(FN_A),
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

    const FIELD_CLASS: TypeId = TypeId(50);

    fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: FIELD_CLASS,
            index,
        }
    }

    #[test]
    fn test_field_window_containing_zero_is_recorded() {
        let callees =
            CalleeSummaries::default().with_field_windows([(slot(0), Interval::range(0, 27))]);
        assert_eq!(
            callees.field_window(FIELD_CLASS, 0),
            Some(Interval::range(0, 27))
        );
    }

    #[test]
    fn test_field_window_excluding_zero_is_not_recorded() {
        let callees = CalleeSummaries::default().with_field_windows([
            (slot(0), Interval::range(1, 5)),
            (slot(1), Interval::range(-5, -1)),
        ]);
        assert_eq!(callees.field_window(FIELD_CLASS, 0), None);
        assert_eq!(callees.field_window(FIELD_CLASS, 1), None);
    }

    #[test]
    fn test_summary_of_an_empty_table_is_none() {
        let callees = CalleeSummaries::default();
        assert!(callees.is_empty());
        assert!(callees.summary_of(&method(CLASS_A)).is_none());
    }
}
