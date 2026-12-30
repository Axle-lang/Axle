//! The bounded slots of one function that a pass may take as a premise.
//!
//! A local or parameter typed `i32<1..9>` holds `1` through `8` at every read,
//! because every store into it went through the window check. That promise is
//! stated in the program and does not depend on where a read sits, so a pass that
//! runs *before* every code-motion row may use it: a motion moves a read to a
//! place the value flow never described, and a declared window is the one kind of
//! fact that is still true there. A flow fact (`range`'s interval at a node) is
//! not, which is why nothing else may be read before the motions.
//!
//! The engine answers by slot, never by position, and is recomputed per function
//! and never persisted: a persisted copy would be keyed by ids that inlining and
//! instantiation renumber.
//!
//! # Which slots count
//!
//! Only a slot the body neither writes nor takes the address of
//! ([`axle_hir::stmt::HirBlock::binding_writes`]). The window survives a plain store,
//! but an address is the one channel that skips the store check, and the write set
//! cannot tell the two apart, so a reassigned slot is left out. A declaration with
//! an inverted window (`lo > hi`) is a window the lowering refuses and states no
//! premise; an id declared twice is ambiguous and states none either.
//!
//! # Which way it errs
//!
//! Every refusal is `None`, which costs an optimisation. The only way to be wrong
//! is to answer a window for a slot that can hold a value outside it, and every
//! shape that could — a write, an address, a duplicate declaration — is refused.

use std::collections::HashMap;
use std::hash::Hash;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;

/// The window of every never-written bounded local and parameter of one function.
#[derive(Debug, Default, Clone)]
pub struct BoundedSlots {
    locals: HashMap<LocalId, Interval>,
    params: HashMap<ParamId, Interval>,
}

impl BoundedSlots {
    /// The premises `function` states: one window per bounded slot its body never
    /// writes and never takes the address of.
    #[must_use]
    pub fn of(function: &HirFunction) -> Self {
        let written = function.body.binding_writes();
        let locals = premises(
            function.locals.iter().map(|local| (local.id, &local.ty)),
            |id| written.locals.contains(&id),
        );
        let params = premises(
            function.params.iter().map(|param| (param.id, &param.ty)),
            |id| written.params.contains(&id),
        );
        Self { locals, params }
    }

    /// The window of local `id`, when it is a premise.
    #[must_use]
    pub fn local(&self, id: LocalId) -> Option<Interval> {
        self.locals.get(&id).copied()
    }

    /// The window of parameter `id`, when it is a premise.
    #[must_use]
    pub fn param(&self, id: ParamId) -> Option<Interval> {
        self.params.get(&id).copied()
    }

    /// The window a read of a premise slot holds; `None` for any other
    /// expression, including a read of a slot that is not a premise.
    #[must_use]
    pub fn read(&self, expr: &HirExpr) -> Option<Interval> {
        if let HirExprKind::Local(id) = expr.kind {
            return self.local(id);
        }
        if let HirExprKind::Param(id) = expr.kind {
            return self.param(id);
        }
        None
    }

    /// The value `expr` is known to hold with no flow at all: the single point of
    /// an integer literal, or the window of a premise slot's read.
    #[must_use]
    pub fn value_of(&self, expr: &HirExpr) -> Option<Interval> {
        match expr.as_int_literal() {
            Some(literal) => Some(Interval::constant(literal)),
            None => self.read(expr),
        }
    }

    /// `true` when the function states no premise at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.params.is_empty()
    }
}

/// The declared window of `ty`, `None` for a type with none or an inverted one.
fn declared_interval(ty: &HirType) -> Option<Interval> {
    ty.declared_window()
        .and_then(|declared| declared.window())
        .map(|window| window.interval())
}

/// One premise per slot of `slots` that declares a window and is not written.
///
/// A second entry for an id marks it ambiguous: a table with holes or aliased ids
/// must not let the later declaration speak for the earlier one's reads.
fn premises<'ty, Id: Copy + Eq + Hash>(
    slots: impl Iterator<Item = (Id, &'ty HirType)>,
    is_written: impl Fn(Id) -> bool,
) -> HashMap<Id, Interval> {
    let mut declared: HashMap<Id, Option<Interval>> = HashMap::new();
    for (id, ty) in slots {
        let window = match is_written(id) {
            true => None,
            false => declared_interval(ty),
        };
        declared
            .entry(id)
            .and_modify(|premise| *premise = None)
            .or_insert(window);
    }
    declared
        .into_iter()
        .filter_map(|(id, window)| window.map(|window| (id, window)))
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::BoundedWindow;

    use axle_hir::expr::{HirAssignExpr, HirLValue};
    use axle_hir::program::{HirLocal, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const LOCAL: LocalId = LocalId::new(3);
    const PARAM: ParamId = ParamId::new(0);

    fn bounded(lo: i128, hi: i128) -> HirType {
        HirType::bounded(HirType::I32, BoundedWindow { lo, hi })
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::FIRST, Span::dummy(), HirType::I32, kind)
    }

    fn statement(kind: HirExprKind) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr(kind)), Span::dummy())
    }

    fn body(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn local(id: LocalId, ty: HirType) -> HirLocal {
        HirLocal {
            id,
            name: "d".into(),
            ty,
            ..Default::default()
        }
    }

    fn param(id: ParamId, ty: HirType) -> HirParameter {
        HirParameter {
            id,
            name: "d".into(),
            ty,
            ..Default::default()
        }
    }

    fn function(locals: Vec<HirLocal>, params: Vec<HirParameter>, body: HirBlock) -> HirFunction {
        HirFunction {
            locals,
            params,
            body,
            ..Default::default()
        }
    }

    fn with_local(ty: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        function(vec![local(LOCAL, ty)], Vec::new(), body(stmts))
    }

    fn with_param(ty: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        function(Vec::new(), vec![param(PARAM, ty)], body(stmts))
    }

    fn assign(target: HirLValue) -> HirStmt {
        statement(HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(expr(HirExprKind::IntLiteral(1))),
        }))
    }

    fn address_of_local() -> HirStmt {
        statement(HirExprKind::AddrOf(Box::new(expr(HirExprKind::Local(
            LOCAL,
        )))))
    }

    #[test]
    fn test_of_unwritten_local_answers_its_window() {
        let slots = BoundedSlots::of(&with_local(bounded(1, 8), Vec::new()));
        assert_eq!(slots.local(LOCAL), Some(Interval::range(1, 8)));
    }

    #[test]
    fn test_of_unwritten_param_answers_its_window() {
        let slots = BoundedSlots::of(&with_param(bounded(1, 8), Vec::new()));
        assert_eq!(slots.param(PARAM), Some(Interval::range(1, 8)));
    }

    #[test]
    fn test_of_local_and_param_do_not_answer_for_each_other() {
        let slots = BoundedSlots::of(&with_local(bounded(1, 8), Vec::new()));
        assert_eq!(slots.param(ParamId::new(u32::from(LOCAL))), None);
        let slots = BoundedSlots::of(&with_param(bounded(1, 8), Vec::new()));
        assert_eq!(slots.local(LocalId::new(u32::from(PARAM))), None);
    }

    #[test]
    fn test_of_reassigned_local_is_not_a_premise() {
        let f = with_local(
            bounded(1, 8),
            vec![assign(HirLValue::Local(LOCAL)), address_of_local()],
        );
        assert_eq!(BoundedSlots::of(&f).local(LOCAL), None);
    }

    #[test]
    fn test_of_reassigned_param_is_not_a_premise() {
        let f = with_param(bounded(1, 8), vec![assign(HirLValue::Param(PARAM))]);
        assert_eq!(BoundedSlots::of(&f).param(PARAM), None);
    }

    #[test]
    fn test_of_address_taken_local_is_not_a_premise() {
        let f = with_local(bounded(1, 8), vec![address_of_local()]);
        assert_eq!(BoundedSlots::of(&f).local(LOCAL), None);
    }

    #[test]
    fn test_of_address_taken_param_is_not_a_premise() {
        let f = with_param(
            bounded(1, 8),
            vec![statement(HirExprKind::AddrOf(Box::new(expr(
                HirExprKind::Param(PARAM),
            ))))],
        );
        assert_eq!(BoundedSlots::of(&f).param(PARAM), None);
    }

    #[test]
    fn test_of_write_to_another_slot_leaves_this_one_a_premise() {
        let other = LocalId::new(u32::from(LOCAL) + 1);
        let f = function(
            vec![local(LOCAL, bounded(1, 8)), local(other, HirType::I32)],
            Vec::new(),
            body(vec![assign(HirLValue::Local(other))]),
        );
        assert_eq!(
            BoundedSlots::of(&f).local(LOCAL),
            Some(Interval::range(1, 8))
        );
    }

    #[test]
    fn test_of_inverted_window_is_not_a_premise() {
        let slots = BoundedSlots::of(&with_local(bounded(8, 1), Vec::new()));
        assert_eq!(slots.local(LOCAL), None);
    }

    #[test]
    fn test_of_window_containing_zero_keeps_the_zero() {
        let slots = BoundedSlots::of(&with_local(bounded(0, 8), Vec::new()));
        assert_eq!(slots.local(LOCAL), Some(Interval::range(0, 8)));
    }

    #[test]
    fn test_of_negative_window_is_answered_as_declared() {
        let slots = BoundedSlots::of(&with_local(bounded(-3, 8), Vec::new()));
        assert_eq!(slots.local(LOCAL), Some(Interval::range(-3, 8)));
    }

    #[test]
    fn test_of_plain_integer_is_not_a_premise() {
        let slots = BoundedSlots::of(&with_local(HirType::I32, Vec::new()));
        assert_eq!(slots.local(LOCAL), None);
        assert!(slots.is_empty());
    }

    #[test]
    fn test_of_empty_function_is_empty() {
        assert!(BoundedSlots::of(&HirFunction::default()).is_empty());
    }

    #[test]
    fn test_of_local_declared_twice_is_ambiguous() {
        let f = function(
            vec![local(LOCAL, bounded(1, 8)), local(LOCAL, bounded(1, 8))],
            Vec::new(),
            body(Vec::new()),
        );
        assert_eq!(BoundedSlots::of(&f).local(LOCAL), None);
    }

    #[test]
    fn test_read_answers_only_a_premise_slot() {
        let slots = BoundedSlots::of(&with_local(bounded(1, 8), Vec::new()));
        assert_eq!(
            slots.read(&expr(HirExprKind::Local(LOCAL))),
            Some(Interval::range(1, 8))
        );
        assert_eq!(
            slots.read(&expr(HirExprKind::Local(LocalId::new(99)))),
            None
        );
        assert_eq!(slots.read(&expr(HirExprKind::IntLiteral(4))), None);
    }

    #[test]
    fn test_value_of_literal_is_a_point_and_a_premise_read_is_its_window() {
        let slots = BoundedSlots::of(&with_local(bounded(1, 8), Vec::new()));
        assert_eq!(
            slots.value_of(&expr(HirExprKind::IntLiteral(4))),
            Some(Interval::constant(4))
        );
        assert_eq!(
            slots.value_of(&expr(HirExprKind::Local(LOCAL))),
            Some(Interval::range(1, 8))
        );
        assert_eq!(
            slots.value_of(&expr(HirExprKind::Local(LocalId::new(99)))),
            None
        );
    }
}
