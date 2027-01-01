//! The walk that finds the names a body parks, one appearance at a time.
//!
//! Entry: a body or one [`Part`] of it, and what each callee does with its
//! arguments. Exit: the names parked there, and the renames met on the way.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{
    Binding, CaptureSource, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_lvalue, walk_hir_pattern, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::cfg::descent::Part;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::renames::{Rename, Renames};
use super::RetainsArgument;

/// What a callee does with the arguments it is given.
#[derive(Clone, Copy)]
pub(super) struct ArgumentFacts<'a> {
    pub(super) facts: &'a OwnershipFacts,
    pub(super) retains: RetainsArgument<'a>,
}

impl ArgumentFacts<'_> {
    /// Whether the callee keeps the argument at `position` and does not answer with it.
    pub(super) fn takes_for_good(&self, target: &HirCallTarget, position: usize) -> bool {
        let is_the_result = self.facts.result_alias(target).whole_input() == Some(position);
        (self.retains)(target, position) && !is_the_result
    }
}

/// The walk of a body, or of one part of it.
pub(super) struct Scan<'a> {
    arguments: ArgumentFacts<'a>,
    /// The names parked where the walk went, before their renames are joined.
    pub(super) parked: HashSet<Binding>,
    pub(super) renames: Renames,
    /// The names whose block must have no other name: a `drop` releases it, or a
    /// returned literal holds it beside another part.
    sole_names: Vec<Binding>,
}

impl<'a> Scan<'a> {
    fn new(arguments: ArgumentFacts<'a>) -> Self {
        Self {
            arguments,
            parked: HashSet::new(),
            renames: Renames::default(),
            sole_names: Vec::new(),
        }
    }

    /// Reads the whole of `body`. Its own tail is returned like a `return` operand;
    /// a nested block's tail is an intermediate value and is read as a name.
    pub(super) fn of_body(body: &HirBlock, arguments: ArgumentFacts<'a>) -> Self {
        let mut scan = Self::new(arguments);
        for stmt in &body.stmts {
            scan.visit_stmt(stmt);
        }
        if let Some(result) = body.result.as_deref() {
            scan.visit_returned(result);
        }
        scan
    }

    /// The names parked by what one node of the flow graph evaluates.
    pub(super) fn parked_by(part: Part<'_>, arguments: ArgumentFacts<'a>) -> HashSet<Binding> {
        let mut scan = Self::new(arguments);
        match part {
            Part::Stmt(stmt) => scan.visit_stmt(stmt),
            Part::Expr(value) => scan.visit_expr(value),
            Part::Tail(value) => scan.visit_returned(value),
            Part::Pattern(pattern) => walk_hir_pattern(&mut scan, pattern),
            Part::Synthetic => {}
        }
        scan.parked
    }

    /// The names whose block must have no other name, and has one. A `drop` of such a
    /// name leaves the other reading a released block, and two payloads of one enum
    /// must not be one block.
    pub(super) fn sole_names_with_another(&self) -> impl Iterator<Item = Binding> + '_ {
        self.sole_names
            .iter()
            .copied()
            .filter(|name| self.renames.include(*name))
    }

    /// The name whose value `value` is: a bare one, through the casts that keep
    /// its object, or the argument a call is proven to hand back.
    fn name_behind(&self, value: &HirExpr) -> Option<Binding> {
        let value = value.peel_object_casts();
        let Some(result) = value.produced_by_call() else {
            return Binding::named_by(value);
        };
        match self.arguments.facts.result_alias(&result.call.target) {
            ResultAlias::Input { index } => self.name_behind(result.call.args.get(index)?),
            ResultAlias::Unread | ResultAlias::AnyInput | ResultAlias::NoInput => None,
        }
    }

    /// An operand the function hands to its caller: a bare name, or a value
    /// block whose tail is one, is returned rather than parked. The block's
    /// statements still run through the scan.
    ///
    /// The name is read through the casts that keep its object: `return l`
    /// into a `T | null` return is `l` wrapped in a nullable widening, and it
    /// hands the caller the same block. A rename reads through them too; an
    /// argument keeps reading the bare name.
    fn visit_returned(&mut self, value: &HirExpr) {
        let returned_name = |operand: &HirExpr| Binding::named_by(operand.peel_object_casts());
        match &value.kind {
            HirExprKind::Block(block)
                if block.result.as_deref().and_then(returned_name).is_some() =>
            {
                for stmt in &block.stmts {
                    self.visit_stmt(stmt);
                }
            }
            _ if value.literal_parts().is_some() => self.visit_returned_literal(value),
            _ if returned_name(value).is_some() => {}
            _ => self.visit_expr(value),
        }
    }

    /// A returned literal takes its parts out with it, so a name written in one is
    /// handed to the caller like a returned name.
    ///
    /// An object written in two parts has two owners inside the value: a name
    /// repeated is parked, and so is one of several that has a second name.
    /// `E::V(a, a.me())` repeats `a`.
    fn visit_returned_literal(&mut self, literal: &HirExpr) {
        let mut handed = Vec::new();
        self.hand_parts_over(literal, &mut handed);
        if handed.len() > 1 {
            self.sole_names.extend(handed);
        }
    }

    /// Adds to `handed` the names `value` takes out: the binding it holds, or, for
    /// a literal inside the returned one, the ones its own parts hold. A number is
    /// copied, so its name takes nothing out.
    fn hand_parts_over(&mut self, value: &HirExpr, handed: &mut Vec<Binding>) {
        if let Some(parts) = value.literal_parts() {
            for part in parts {
                self.hand_parts_over(part, handed);
            }
            return;
        }
        self.visit_unless_a_name(value);
        if value.ty.is_primitive_or_void() {
            return;
        }
        match self.name_behind(value) {
            Some(name) if handed.contains(&name) => {
                self.parked.insert(name);
            }
            Some(name) => handed.push(name),
            None => {}
        }
    }

    /// Read a value that hands a name on. The bare name is no use beyond that; a
    /// call that hands it back still runs, and may keep its other arguments.
    fn visit_unless_a_name(&mut self, value: &HirExpr) {
        match Binding::named_by(value.peel_object_casts()) {
            Some(_) => {}
            None => self.visit_expr(value),
        }
    }

    /// Records the rename `stmt` is, `false` when it is none: the value it fills
    /// a local with is no other binding's.
    fn note_rename(&mut self, stmt: &HirStmt) -> bool {
        let Some((alias, value)) = Rename::filled_by(stmt) else {
            return false;
        };
        let Some(origin) = self.name_behind(value) else {
            return false;
        };
        self.renames.add(Rename { alias, origin });
        self.visit_unless_a_name(value);
        true
    }

    /// `name = new C(.., name, ..)` with a constructor that takes the argument:
    /// the object the old value goes into is stored back under the same name, so
    /// the name stays the only holder of both. A constructor that does not take
    /// it leaves the binding live beside the new object, and any other read of
    /// the name inside the value parks it as usual. A value that is not a new
    /// object is read whole.
    fn visit_stored_into_itself(&mut self, target: LocalId, value: &HirExpr) {
        let allocation = value.peel_transparent();
        if allocation.allocation_args().is_none() {
            self.visit_expr(value);
            return;
        }
        for argument in self.arguments.facts.allocation_ctor_args(allocation) {
            match argument.consumes_local(target) {
                true => {}
                false => self.visit_expr(argument.value),
            }
        }
    }

    /// The names `call` keeps past its return are parked, and any other argument is read
    /// whole.
    fn visit_arguments(&mut self, call: &HirCallExpr) {
        for (position, argument) in call.args.iter().enumerate() {
            let Some(name) = Binding::named_by(argument) else {
                self.visit_expr(argument);
                continue;
            };
            if (self.arguments.retains)(&call.target, position) {
                self.parked.insert(name);
            }
        }
    }

    /// A bulk array statement is the loop `dst[i] = src[i]` folded into one
    /// node: its buffers are index receivers there, so a bare name in that
    /// position reads elements and parks nothing. Any other shape in a base
    /// position, and every value operand, is read as usual.
    fn visit_bulk_array(&mut self, stmt: &HirStmt) {
        let Some(operands) = stmt.kind.bulk_array_operands() else {
            return walk_hir_stmt(self, stmt);
        };
        for base in operands.bases {
            if Binding::named_by(base).is_none() {
                self.visit_expr(base);
            }
        }
        for value in operands.values {
            self.visit_expr(value);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.note_rename(stmt) {
            return;
        }
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.visit_returned(value),
            HirStmtKind::Free(operand) if Binding::named_by(operand).is_some() => {
                self.sole_names.extend(Binding::named_by(operand));
            }
            HirStmtKind::ArrayFill(_) | HirStmtKind::ArrayCopy(_) | HirStmtKind::ArrayMove(_) => {
                self.visit_bulk_array(stmt)
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.parked.insert(Binding::Local(*id));
            }
            HirExprKind::Param(id) => {
                self.parked.insert(Binding::Param(*id));
            }
            HirExprKind::Index(index) if Binding::named_by(&index.receiver).is_some() => {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if Binding::named_by(&len.receiver).is_some() => {}
            HirExprKind::Field(field) if Binding::named_by(&field.receiver).is_some() => {}
            HirExprKind::CmpBinary(compared) => {
                self.visit_unless_a_name(&compared.lhs);
                self.visit_unless_a_name(&compared.rhs);
            }
            HirExprKind::Await(wait) if Binding::named_by(&wait.future).is_some() => {}
            HirExprKind::AwaitTimeout(wait) if Binding::named_by(&wait.future).is_some() => {
                self.visit_expr(&wait.deadline);
            }
            HirExprKind::Assign(assign) => match assign.target {
                HirLValue::Local(target) => self.visit_stored_into_itself(target, &assign.value),
                HirLValue::Param(_)
                | HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => walk_hir_expr(self, expr),
            },
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                self.visit_arguments(call);
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Index { receiver, idx, .. } if Binding::named_by(receiver).is_some() => {
                self.visit_expr(idx);
            }
            HirLValue::Field { receiver, .. } if Binding::named_by(receiver).is_some() => {}
            _ => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.parked.insert(Binding::Local(*id));
        }
    }
}
