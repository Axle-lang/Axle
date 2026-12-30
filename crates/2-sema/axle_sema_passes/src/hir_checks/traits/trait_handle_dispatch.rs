//! E0610 — a trait that is dispatched has a **handle-class** declarer.
//!
//! A stdlib handle class's instances are `i64` registry indices: the Axle value
//! *is* the index. Trait dispatch is a `switch` over the `__type_id` a receiver
//! **pointer** carries in its header, and the body reached is called with that
//! pointer, while a handle class's methods declare their receiver `User(class)`,
//! lowered to `i64`. The two conventions cannot meet on one method.
//!
//! # Why the refusal is on the dispatch, not the declaration
//!
//! The `: Closeable` clause on a handle class is load-bearing: `Socket` and its streams
//! declare `: Closeable`, which
//! [`closeable_check`](crate::hir_checks::closeable_check) reads to know an
//! unreleased local is a leak.
//!
//! No call dispatches *through* `Closeable`, so rejecting the declaration would
//! remove that check to prevent a call nobody makes.
//!
//! The gate is the pair: a call site dispatching through a trait, and an
//! declarer it can reach whose receiver is a handle. A call reaches the
//! classes serving its receiver's trait, so a stream dispatching `close` does
//! not reach `Process` even though both are `Closeable`. Without it the pair fails in
//! `module.verify()` as `Call parameter type does not match function
//! signature!`, on a mangled symbol, in the unit holding the call.
//!
//! # Reach
//!
//! The verdict needs both halves in **one** `HirProgram`: the dispatch (this
//! unit's call targets) and the handle class (its synthesised types).
//!
//! The stdlib compiles one module per blob, so a trait dispatched from another
//! module is caught only when the dispatching module also names the handle
//! class. A user compilation has no such seam.
//!
//! # Why it is ungated
//!
//! [`value_trait_use`](crate::hir_checks::value_trait_use) (E0605) and
//! [`trait_field_gate`](crate::hir_checks::trait_field_gate) (E0709) run only
//! on a full user compilation: they conclude from an **absence**, which a
//! partial view cannot establish.
//!
//! This one concludes from a **presence** (a dispatch and a handle receiver in
//! the unit being compiled), so the stdlib build runs it too.
//!
//! Entry: a lowered [`HirProgram`] whose `trait_dispatch_rows` are final —
//! hence a driver statement, not a `checks_schedule` row, as for its neighbours
//! (`check_pass_is_scheduled.sh`'s allowlist).
//!
//! Exit: diagnostics only.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::pretty::type_name;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::error::SemanticError;

/// Reject every `(trait, handle class)` pair a call site dispatches to. One
/// E0610 per pair, at the first call that reaches it.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // The common case: no handle class at all.
    if program.stdlib_handle_classes.is_empty() {
        return;
    }
    let reached = DispatchCollector::collect(program);

    // Collected in a `HashMap`; sort so diagnostics are stable.
    let mut offending: Vec<((TypeId, TypeId), Span)> = reached.into_iter().collect();
    offending.sort_by_key(|(slot, _)| *slot);

    for ((trait_id, class_id), span) in offending {
        // An unresolved name is a table inconsistency, not a user error; report what is known.
        let class_name = type_name(&program.types, class_id).unwrap_or("<class>");
        let trait_name = type_name(&program.types, trait_id).unwrap_or("<trait>");
        errors.push(SemanticError::handle_class_declares_trait(
            class_name, trait_name, span,
        ));
    }
}

/// Every `(trait, handle class)` pair some call dispatches to, with the first
/// call site that does.
///
/// Read off the calls, not `trait_dispatch_rows`: a row exists for every
/// declarer, but only a call forces the two conventions to meet, and only
/// on the classes it can reach (`HirProgram::trait_call_classes`, the classes
/// serving the receiver's trait). The call site is the span, since a
/// synthesised handle class has no declaration here.
struct DispatchCollector<'p> {
    program: &'p HirProgram,
    reached: HashMap<(TypeId, TypeId), Span>,
}

impl<'p> DispatchCollector<'p> {
    fn collect(program: &'p HirProgram) -> HashMap<(TypeId, TypeId), Span> {
        let mut v = DispatchCollector {
            program,
            reached: HashMap::new(),
        };
        for f in &program.functions {
            walk_hir_block(&mut v, &f.body);
        }
        v.reached
    }
}

impl HirVisit for DispatchCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::TraitMethod { trait_id, .. } = &c.target {
                let receiver = c.args.first().map_or(&HirType::Unit, |arg| &arg.ty);
                for class in self.program.trait_call_classes(*trait_id, receiver) {
                    if self.program.stdlib_handle_classes.contains(&class) {
                        self.reached
                            .entry((*trait_id, class))
                            .or_insert(c.callee_span);
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::positions::TraitMethodIndex;

    use axle_hir::expr::HirCallExpr;
    use axle_hir::program::{HirFunction, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A program holding a trait with one method, a handle class implementing
    /// it, and the dispatch row between them. `dispatched` decides whether a
    /// function body actually calls through the trait — the only thing that
    /// separates the accepted shape from the rejected one.
    fn program_with(dispatched: bool) -> HirProgram {
        let mut p = HirProgram::default();
        let trait_id = p.push_type(HirTypeDef::Trait {
            name: "Sink".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: sp(),
        });
        let class_id = p.push_type(HirTypeDef::Class {
            name: "NativeSink".into(),
            base: None,
            traits: vec![trait_id],
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: sp(),
        });
        p.add_stdlib_handle_class(class_id);
        p.trait_dispatch_rows
            .insert((trait_id, class_id), Vec::new());

        let body = if dispatched {
            let call = HirExpr::new(
                HirNodeId::FIRST,
                sp(),
                HirType::Unit,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::TraitMethod {
                        trait_id,
                        method_index: TraitMethodIndex::new(0),
                    },
                    args: Vec::new(),
                    callee_span: sp(),
                    effect: Default::default(),
                }),
            );
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())]
        } else {
            Vec::new()
        };
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(body, sp()),
            span: sp(),
            ..Default::default()
        });
        p
    }

    /// The rejected shape: a call dispatches through the trait, and the
    /// declarer is a handle.
    #[test]
    fn test_dispatched_trait_with_a_handle_declarer_is_rejected() {
        let mut errors = Vec::new();
        check(&program_with(true), &mut errors);
        assert_eq!(errors.len(), 1, "expected one E0610, got: {errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0610);
    }

    /// The accepted shape, and the reason the gate is on the pair rather than
    /// on the declaration: `Socket`, `SocketInputStream` and
    /// `SocketOutputStream` all declare `: Closeable`, which is what the
    /// resource-leak check reads, and nothing dispatches through it. Rejecting
    /// the declaration would take that check away to prevent a call nobody
    /// makes.
    #[test]
    fn test_undispatched_trait_with_a_handle_declarer_is_accepted() {
        let mut errors = Vec::new();
        check(&program_with(false), &mut errors);
        assert!(
            errors.is_empty(),
            "implementing a trait nothing dispatches through must stand: {errors:?}"
        );
    }

    /// A call dispatching through `trait_id`: the check reads only the call's
    /// target, so the receiver and the arguments are left empty.
    fn call_through(trait_id: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::FIRST,
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::TraitMethod {
                    trait_id,
                    method_index: TraitMethodIndex::new(0),
                },
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A second handle class implementing `trait_id`, registered as a stdlib
    /// handle and given the dispatch row the vtable build would have written.
    fn register_handle_declarer(p: &mut HirProgram, trait_id: TypeId) -> TypeId {
        let class_id = p.push_type(HirTypeDef::Class {
            name: "NativeSource".into(),
            base: None,
            traits: vec![trait_id],
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: sp(),
        });
        p.add_stdlib_handle_class(class_id);
        p.trait_dispatch_rows
            .insert((trait_id, class_id), Vec::new());
        class_id
    }

    /// The verdict is on the pair: a handle set that does not name the class
    /// holding the dispatched trait's row leaves that row alone.
    #[test]
    fn test_dispatched_trait_with_a_non_handle_declarer_is_accepted() {
        const UNRELATED_CLASS: TypeId = TypeId::new(99);
        let mut p = program_with(true);
        p.stdlib_handle_classes.clear();
        p.add_stdlib_handle_class(UNRELATED_CLASS);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// A dispatch through a trait the handle class does not declare leaves
    /// that class alone: only a row for the dispatched trait is a conflict.
    #[test]
    fn test_dispatch_through_an_unrelated_trait_is_accepted() {
        let mut p = program_with(false);
        let other = p.push_type(HirTypeDef::Trait {
            name: "Other".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: sp(),
        });
        let body = vec![HirStmt::new(
            HirStmtKind::Expression(call_through(other)),
            sp(),
        )];
        p.push_function(HirFunction {
            name: "g".into(),
            body: HirBlock::new(body, sp()),
            span: sp(),
            ..Default::default()
        });
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// One E0610 per offending pair: two handle declarers of a dispatched trait
    /// are two conflicts, not one report folded over the trait.
    #[test]
    fn test_dispatched_trait_with_two_handle_declarers_emits_two_e0610() {
        let mut p = program_with(true);
        let sink = TypeId::new(0);
        register_handle_declarer(&mut p, sink);
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors.iter().all(|e| e.code == ErrorCode::E0610),
            "{errors:?}"
        );
    }

    /// The row is what the vtable build wrote for a real declarer; with no row
    /// the handle class has no dispatch to conflict with, so nothing is reported.
    #[test]
    fn test_dispatched_trait_without_a_dispatch_row_is_accepted() {
        let mut p = program_with(true);
        p.trait_dispatch_rows.clear();
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
