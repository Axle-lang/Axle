//! E0610 — a trait that is dispatched has a **handle-class** implementor.
//!
//! A stdlib handle class's instances are `i64` registry indices: the native
//! side owns the object and the Axle value *is* the index. Trait dispatch is a
//! `switch` over the `__type_id` a receiver **pointer** carries in its leading
//! header slot, and a body reached that way is called with that pointer — while
//! a handle class's methods declare their receiver `User(class)`, which codegen
//! lowers to `i64`. The two conventions cannot meet on one method, and nothing
//! reconciles them short of giving the handle an object to live in.
//!
//! # Why the refusal is on the dispatch and not on the declaration
//!
//! `implements` on a handle class is legitimate and load-bearing: `Socket`,
//! `SocketInputStream` and `SocketOutputStream` all declare `: Closeable`, and
//! that is what
//! [`closeable_check`](crate::hir_checks::closeable_check) reads to know an unreleased
//! local is a leak. No call in the repository dispatches *through* `Closeable`,
//! so no receiver is ever passed the wrong way. Rejecting the declaration would
//! take that resource check away to prevent a call nobody makes.
//!
//! So the gate is the pair — a trait some call site dispatches through, and an
//! implementor whose receiver is a handle. That is exactly the shape that
//! produces IR, and exactly the shape that cannot.
//!
//! Without the gate the combination still fails, as
//! `Call parameter type does not match function signature!` out of
//! `module.verify()` — a mangled symbol, naming neither the class nor the
//! trait, in whichever unit holds the call site rather than in the one that
//! wrote `implements`.
//!
//! # What it reaches, and what it does not
//!
//! The verdict needs both halves in **one** `HirProgram`: the dispatch, read
//! off the call targets in this unit's bodies, and the handle class, read off
//! this unit's synthesised types. The standard library compiles one `.axle`
//! module per bitcode blob, so a trait declared in one module and dispatched
//! from another is caught only when the dispatching module also names the
//! handle class — enough to synthesise it. A user compilation is one program
//! and carries no such seam.
//!
//! # Why it is ungated where its two neighbours are not
//!
//! [`value_trait_use`](crate::hir_checks::value_trait_use) (E0605) and
//! [`trait_field_gate`](crate::hir_checks::trait_field_gate) (E0709) run only on a full user
//! compilation, because both conclude from an **absence** — a trait with no
//! implementor, a field whose trait has no box — and an absence is not a fact
//! about a partial view: the standard library's implementors live in other
//! units, and a mid-edit buffer has not finished declaring its own.
//!
//! This one concludes from a **presence**: a dispatch and a handle receiver,
//! both in the unit being compiled. A partial view cannot invent that pair, and
//! the unit that has it is the unit that cannot be compiled — the standard
//! library's own build included. So it runs there too.
//!
//! Entry: a lowered [`HirProgram`] whose `trait_dispatch_rows` are final —
//! which is why it is a driver statement rather than a row of
//! `checks_schedule`, alongside its two neighbours and for the same reason
//! (`check_pass_is_scheduled.sh`'s allowlist).
//! Exit: diagnostics only; the program is not touched.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirProgram, TypeId};

use crate::error::SemanticError;
use crate::pretty::type_name;

/// Reject every `(trait, handle class)` pair whose trait some call site
/// dispatches through. One E0610 per pair, at the dispatch.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    // Nothing to reject if the program has no handle class at all — the common
    // case for a user program that never touches a socket or a file handle.
    if program.stdlib_handle_classes.is_empty() {
        return;
    }
    let dispatched = DispatchCollector::collect(program);
    if dispatched.is_empty() {
        return;
    }

    // Deterministic order: `trait_dispatch_rows` is a `HashMap`, so its
    // iteration order is not a fact about the program and would shuffle the
    // diagnostics between runs.
    let mut offending: Vec<(TypeId, TypeId)> = program
        .trait_dispatch_rows
        .keys()
        .filter(|(trait_id, class_id)| {
            dispatched.contains_key(trait_id) && program.stdlib_handle_classes.contains(class_id)
        })
        .copied()
        .collect();
    offending.sort_by_key(|(t, c)| (t.0, c.0));

    for (trait_id, class_id) in offending {
        // A name that does not resolve is an inconsistency between the type
        // table and the dispatch rows that table's own ids built — not a user
        // error, and not a reason to say nothing about a program that cannot be
        // compiled. Name what is known and still report.
        let class_name = type_name(&program.types, class_id).unwrap_or("<class>");
        let trait_name = type_name(&program.types, trait_id).unwrap_or("<trait>");
        let Some(span) = dispatched.get(&trait_id).copied() else {
            continue;
        };
        errors.push(SemanticError::handle_class_implements_trait(
            class_name, trait_name, span,
        ));
    }
}

/// Every trait id some call in the program dispatches through, paired with the
/// first call site that does.
///
/// Read off the call targets rather than off `trait_dispatch_rows`: a row
/// exists for every implementor whether or not anything calls through the
/// trait, and it is the call that forces the two receiver conventions to meet.
///
/// The call site is what the diagnostic points at. A synthesised handle class
/// has no declaration in this source — its span is the reference that triggered
/// the synthesis — so pointing at its "declaration" lands the caret on a type
/// annotation the reader cannot act on, under a message that says *dispatched
/// here*.
struct DispatchCollector {
    traits: HashMap<TypeId, Span>,
}

impl DispatchCollector {
    /// Every trait some function body dispatches through, with the first call
    /// site that does.
    fn collect(program: &HirProgram) -> HashMap<TypeId, Span> {
        let mut v = DispatchCollector {
            traits: HashMap::new(),
        };
        for f in &program.functions {
            walk_hir_block(&mut v, &f.body);
        }
        v.traits
    }
}

impl HirVisit for DispatchCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::TraitMethod { trait_id, .. } = &c.target {
                self.traits.entry(*trait_id).or_insert(c.callee_span);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        HirBlock, HirCallExpr, HirFunction, HirNodeId, HirStmt, HirStmtKind, HirType, HirTypeDef,
    };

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
                        method_index: 0,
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
    /// implementor is a handle.
    #[test]
    fn test_dispatched_trait_with_a_handle_implementor_is_rejected() {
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
    fn test_undispatched_trait_with_a_handle_implementor_is_accepted() {
        let mut errors = Vec::new();
        check(&program_with(false), &mut errors);
        assert!(
            errors.is_empty(),
            "implementing a trait nothing dispatches through must stand: {errors:?}"
        );
    }
}
