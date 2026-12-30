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
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;
use axle_interval::Interval;

use axle_hir::expr::HirCallTarget;
use axle_hir::program::{HirProgram, HirReturnBound};

use crate::hir_analyses::callee_lists::CalleeLists;

/// The function each `(class, method)` slot of the program runs.
type MethodTable = HashMap<(TypeId, MethodId), FunctionId>;

/// The published return summaries, with what the program declares about its calls
/// and fields.
///
/// Cloned once per interpreted body, so the declarations are shared rather than
/// copied.
#[derive(Clone, Default)]
pub(crate) struct CalleeSummaries {
    bounds: HashMap<FunctionId, HirReturnBound>,
    declared: Rc<Declarations>,
}

/// Two values are equal when a body interpreted under either reads the same. The
/// declarations are compared by identity: two readings of one program are told
/// apart, which costs a visit and never an answer.
impl PartialEq for CalleeSummaries {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.declared, &other.declared) && self.bounds == other.bounds
    }
}

/// What the signatures and the field types of a program declare, which no analysis
/// changes.
#[derive(Default)]
struct Declarations {
    /// Resolves a method call to the function a summary is keyed by.
    methods: MethodTable,
    /// The window each function's signature declares for its result. Every
    /// `return` stores through the window check, so a call to the function yields
    /// a value inside it whatever any summary says.
    return_windows: HashMap<FunctionId, Interval>,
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
    field_windows: HashMap<FieldSlot, Interval>,
}

impl CalleeSummaries {
    /// The summaries `program` carries now, over the declarations already read from
    /// it.
    pub(in crate::hir_analyses) fn refreshed_from(&self, program: &HirProgram) -> Self {
        Self {
            bounds: program.fn_return_bounds.clone(),
            declared: Rc::clone(&self.declared),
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
        let mut field_windows = HashMap::new();
        for (origin, def) in &program.types {
            for (index, _) in FieldIndex::numbered(def.declared_fields()) {
                let declared = program.field_window(*origin, index);
                let Some(window) = declared.and_then(|field| field.window()) else {
                    continue;
                };
                let slot = FieldSlot {
                    origin: *origin,
                    index,
                };
                field_windows.extend(Self::field_premise(slot, window.interval()));
            }
        }
        Self {
            bounds: HashMap::new(),
            declared: Rc::new(Declarations {
                methods: program.method_functions().collect(),
                return_windows,
                field_windows,
            }),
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
    pub(crate) fn field_window(&self, origin: TypeId, index: FieldIndex) -> Option<Interval> {
        self.declared
            .field_windows
            .get(&FieldSlot { origin, index })
            .copied()
    }

    /// The summary of the one function `target` names, or `None` when it names
    /// none or the function has not been summarised.
    pub(crate) fn summary_of(&self, target: &HirCallTarget) -> Option<HirReturnBound> {
        self.summary_of_function(self.callee_of(target)?)
    }

    /// The one function `target` names — the resolution every reader of a
    /// summary shares, so a call is never resolved two ways.
    fn callee_of(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.declared.methods.get(&(class, method)).copied())
    }

    /// The summary `function` carries, or `None` when it has none yet.
    pub(in crate::hir_analyses) fn summary_of_function(
        &self,
        function: FunctionId,
    ) -> Option<HirReturnBound> {
        self.bounds.get(&function).copied()
    }

    /// These summaries cut down to the ones the body of `function` can read: those of
    /// the functions it calls by name. What the body derives under the result is
    /// then a function of the body and of the result alone.
    ///
    /// A function `callees` does not know may read any of them, so it keeps them all.
    pub(in crate::hir_analyses) fn read_by(
        &self,
        function: FunctionId,
        callees: &CalleeLists,
    ) -> Self {
        let Some(named) = callees.callees_of(function) else {
            return self.clone();
        };
        let mut bounds = HashMap::new();
        for &callee in named {
            if let Some(summary) = self.summary_of_function(callee) {
                bounds.insert(callee, summary);
            }
        }
        Self {
            bounds,
            declared: Rc::clone(&self.declared),
        }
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
            .and_then(|function| self.declared.return_windows.get(&function).copied())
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
            declared: Rc::new(Declarations {
                methods: methods.into_iter().collect(),
                ..Declarations::default()
            }),
        }
    }

    /// These summaries with `windows` as the declared field windows, for a test
    /// that builds no program.
    #[cfg(test)]
    pub(crate) fn with_field_windows(
        self,
        windows: impl IntoIterator<Item = (FieldSlot, Interval)>,
    ) -> Self {
        let field_windows = windows
            .into_iter()
            .filter_map(|(slot, window)| Self::field_premise(slot, window))
            .collect();
        Self {
            bounds: self.bounds,
            declared: Rc::new(Declarations {
                field_windows,
                ..Declarations::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, HirNodeId};
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::HirExpr;

    use super::*;

    const CLASS_A: TypeId = TypeId::new(40);
    const CLASS_B: TypeId = TypeId::new(41);
    const SLOT: MethodId = MethodId::new(0);
    const FN_A: FunctionId = FunctionId::new(7);
    const FN_B: FunctionId = FunctionId::new(8);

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
            callees.return_range(&method(TypeId::new(99)), &[Interval::constant(0)]),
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
                method_index: TraitMethodIndex::new(0),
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

    const FIELD_CLASS: TypeId = TypeId::new(50);

    fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: FIELD_CLASS,
            index: FieldIndex::new(index),
        }
    }

    #[test]
    fn test_field_window_containing_zero_is_recorded() {
        let callees =
            CalleeSummaries::default().with_field_windows([(slot(0), Interval::range(0, 27))]);
        assert_eq!(
            callees.field_window(FIELD_CLASS, FieldIndex::new(0)),
            Some(Interval::range(0, 27))
        );
    }

    #[test]
    fn test_field_window_excluding_zero_is_not_recorded() {
        let callees = CalleeSummaries::default().with_field_windows([
            (slot(0), Interval::range(1, 5)),
            (slot(1), Interval::range(-5, -1)),
        ]);
        assert_eq!(callees.field_window(FIELD_CLASS, FieldIndex::new(0)), None);
        assert_eq!(callees.field_window(FIELD_CLASS, FieldIndex::new(1)), None);
    }

    #[test]
    fn test_summary_of_an_empty_table_is_none() {
        let callees = CalleeSummaries::default();
        assert!(callees.summary_of(&method(CLASS_A)).is_none());
    }
}
