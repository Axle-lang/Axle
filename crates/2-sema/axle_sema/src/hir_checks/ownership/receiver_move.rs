//! **E0765** — a field of `self` handed to a new owner while `self` keeps it.
//!
//! `new Holder(self.store)` into an `own` parameter, `f(self.buf)` into a
//! consuming one, `other.store = self.store`: each gives the value a second
//! owner while `self` stays the first, so two teardowns release it — `self`'s
//! synthesised destructor and the new owner's. The flow lattice charges a
//! transfer to the binding it comes from (`own o.store` makes `o` dead, E0501
//! on the next read), but `self` outlives every statement of the body and has
//! no state there to spend. This rule refuses the transfer where it is
//! written instead.
//!
//! Which transfers count is not decided here: the three verdicts are
//! [`OwnershipFacts`]'s — `consumes_arg` for a call, `ctor_consumes_arg` for a
//! constructor, `store_consumes` for a store into a place that outlives the
//! binding — the ones the flow tracker applies, so the two rules agree on what
//! moved. A `Shared<T>` handed on is co-ownership, never a sole transfer, and
//! never reaches here.
//!
//! A local bound to such a field (`let s = self.store;`, `s = self.store;`, or
//! `let t = s;` from one that is) names the same object without owning it —
//! the flow lattice seeds every declared local as an owner, so it would let `s`
//! move freely — and carries the field here: handing `s` on, under a cast or
//! not, is refused as handing `self.store` on. A rebinding to anything else
//! clears it; the map is flow-insensitive, so a rebinding in one branch clears
//! it for both, the one direction in which this rule stays silent.
//!
//! Conservative in the refusing direction: a field moved out and refilled
//! before anything reads it (`take(self.store); self.store = new Store();`,
//! or the same through a local) is refused too, since the field's own
//! liveness is not modelled.
//!
//! [`OwnershipFacts`]: axle_hir_facts::ownership::retention::OwnershipFacts

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirStmt, HirStmtKind, LocalId,
    ParamId, PlaceRef,
};
use axle_hir_facts::ownership::param::store_away::outlives_the_binding;
use axle_hir_facts::ownership::retention::OwnershipFacts;

use super::projection::field_path;
use crate::error::SemanticError;

/// Refuse every transfer out of a field of `f`'s receiver.
pub(crate) fn check_function(
    program: &HirProgram,
    facts: &OwnershipFacts,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let Some(receiver) = f.receiver_param() else {
        return;
    };
    let mut visitor = ReceiverMove {
        program,
        facts,
        receiver,
        aliases: HashMap::new(),
        errors,
    };
    visitor.visit_block(&f.body);
}

struct ReceiverMove<'a> {
    program: &'a HirProgram,
    facts: &'a OwnershipFacts,
    /// The receiver as a parameter, for a body that names it that way rather
    /// than as `self`.
    receiver: ParamId,
    /// Locals currently bound to a field of the receiver, with the field's
    /// path. Grown and cleared in source order, as `borrow_escape` tracks its
    /// aliases.
    aliases: HashMap<LocalId, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl ReceiverMove<'_> {
    /// E0765 when `value` is a field of the receiver, or a local bound to one.
    fn refuse_if_receiver_field(&mut self, value: &HirExpr) {
        if let Some(path) = self.names_receiver_field(value) {
            self.errors
                .push(SemanticError::move_out_of_receiver(&path, value.span));
        }
    }

    /// The path of `value` when it is a field projection rooted at the receiver.
    fn receiver_field(&self, value: &HirExpr) -> Option<String> {
        let receiver = self.receiver;
        let receiver_root = |root: PlaceRef<'_>| match root {
            PlaceRef::SelfExpr => Some("self".to_owned()),
            PlaceRef::Param(id) => (*id == receiver).then(|| "self".to_owned()),
            PlaceRef::Local(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::Field(_)
            | PlaceRef::SafeField(_)
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => None,
        };
        field_path(self.program, value, &receiver_root)
    }

    /// The field of the receiver `value` names: directly, through a local
    /// bound to one (itself bound through another), or under a cast — an
    /// upcast into a base-class parameter hands on the same object.
    fn names_receiver_field(&self, value: &HirExpr) -> Option<String> {
        let mut value = value;
        while let HirExprKind::Cast(c) = &value.kind {
            value = &c.expr;
        }
        if let HirExprKind::Local(id) = &value.kind {
            return self.aliases.get(id).cloned();
        }
        self.receiver_field(value)
    }

    /// Record, or clear, what a local is bound to.
    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
        match value.and_then(|v| self.names_receiver_field(v)) {
            Some(path) => {
                self.aliases.insert(local, path);
            }
            None => {
                self.aliases.remove(&local);
            }
        }
    }
}

impl HirVisit for ReceiverMove<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        walk_hir_stmt(self, stmt);
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            self.rebind(d.local, d.init.as_ref());
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            for (i, arg) in c.args.iter().enumerate() {
                if self.facts.consumes_arg(&c.target, i) {
                    self.refuse_if_receiver_field(arg);
                }
            }
        }
        if let (Some(class), Some(args)) = (expr.allocation_ctor_type(), expr.allocation_args()) {
            for (i, arg) in args.iter().enumerate() {
                if self.facts.ctor_consumes_arg(class.0, i) {
                    self.refuse_if_receiver_field(arg);
                }
            }
        }
        if let HirExprKind::Assign(a) = &expr.kind {
            if outlives_the_binding(&a.target) && self.facts.store_consumes(&a.value.ty) {
                self.refuse_if_receiver_field(&a.value);
            }
        }
        walk_hir_expr(self, expr);
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                self.rebind(*id, Some(&a.value));
            }
        }
    }
}
