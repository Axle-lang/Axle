//! Whether every call site inside a class passes a `>= 1` argument.
//!
//! [`positivity`](super::positivity) proves a field `>= 1` from what is stored into it, and
//! the one store it cannot read locally is `self.f = param`: the answer then
//! lives at the *callers*. This module is that walk — enumerate the class's own
//! calls to the method, and ask each one's argument.
//!
//! # What this walk is, and is not
//! It enumerates the calls it can *see* — the ones inside the class — and says
//! whether all of them pass a `>= 1` argument. It does **not** decide whether
//! seeing those is seeing all of them: that gate is the caller's
//! (`positivity::rebind_keeps_positive` refuses anything but a `__`-private
//! method, whose rung forbids an outside caller, so the class's own methods are
//! therefore the complete set). Calling this walk on a public setter would return
//! a true answer about an incomplete set, which is exactly why the gate lives at
//! the call and not here.
//!
//! # Which way it errs
//! A helper with no call site certifies nothing (`found` stays false), a call
//! whose argument is unproven fails the whole discharge, and a call nested under
//! a guard the walk does not carry is simply unproven. Every one of those leaves
//! the field without its floor, so the access keeps its bounds check.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, MethodId, ParamId, TypeId};
use axle_hir_core::ops::CmpOp;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::positivity::{expr_ge_one, ClassScope, PosCtx};
use crate::hir_analyses::relational::domain::decompose::is_self;
use crate::hir_analyses::relational::domain::terms::Term;

/// `true` when method `target` is called at least once in the program and
/// *every* call passes an argument `>= 1` in position `arg_pos`. An argument is
/// `>= 1` when it is locally provable ([`expr_ge_one`]) **or** it is a bare
/// param/local dominated by a guard `arg > self.<positive field>` — since
/// `arg > F` and `F >= 0` give `arg >= 1`. That guarded case is the
/// `reserve(capacity)` → `if (capacity > self.cap) { __growTo(capacity) }` shape.
/// A target with no call site certifies nothing → `false`.
///
/// The walk covers **every** function and lambda in the program, not the class's
/// own methods: the caller has already established that a program walk lists
/// every edge into `target` ([`ClassScope::calls`]), and a public grow helper
/// called from one place is exactly the case that makes the wider walk worth
/// having.
pub(crate) fn all_call_sites_discharge(
    target: FunctionId,
    arg_pos: usize,
    positive: &HashSet<u32>,
    scope: ClassScope<'_>,
) -> bool {
    let mut d = Discharge {
        target,
        arg_pos,
        positive,
        program: scope.program,
        class: scope.class,
        receiver: None,
        reassigned: HashSet::new(),
        body: None,
        found: false,
        all_ok: true,
    };
    for m in scope.program.functions.iter() {
        // A guard `q > self.F` is trustworthy only if `q` is not reassigned in
        // this method (Axle allows reassigning a non-`mut` param).
        d.receiver = m.receiver_param();
        d.reassigned = Term::reassigned_in(&m.body);
        d.body = Some(&m.body);
        d.block(&m.body, &[]);
    }
    for l in scope.program.lambdas.iter() {
        // A lambda body is a call site like any other, and it lives outside
        // `functions` — missing it would call an incomplete set complete.
        d.receiver = None;
        d.reassigned = Term::reassigned_in(&l.body);
        d.body = Some(&l.body);
        d.block(&l.body, &[]);
    }
    d.found && d.all_ok
}

/// Structured call-site walk threading the dominating `arg > self.field` guards
/// (an `if` extends them for its then-arm). A non-`if` statement is scanned for
/// target calls with the guards in force; a call nested under a deeper `if`
/// inside a loop simply keeps its check (conservative).
struct Discharge<'p> {
    target: FunctionId,
    arg_pos: usize,
    positive: &'p HashSet<u32>,
    program: &'p HirProgram,
    class: TypeId,
    /// The receiver of the body currently being walked — a `self.<f>` guard term
    /// is `Field(f)` only for that parameter.
    receiver: Option<ParamId>,
    /// `Local`/`Param` terms reassigned in the method currently being walked —
    /// a guard naming one of them is not carried to a dominated call.
    reassigned: HashSet<Term>,
    /// The body currently being walked, so an argument spelled as a local
    /// (`__rehashInto(self.cap * factor)`) can be proven from that body's own
    /// writes. `None` before the first method.
    body: Option<&'p HirBlock>,
    found: bool,
    all_ok: bool,
}

impl Discharge<'_> {
    fn block(&mut self, b: &HirBlock, guards: &[(Term, u32)]) {
        for s in &b.stmts {
            self.stmt(s, guards);
        }
        if let Some(r) = &b.result {
            self.scan(r, guards);
        }
    }

    fn stmt(&mut self, s: &HirStmt, guards: &[(Term, u32)]) {
        if let HirStmtKind::If(f) = &s.kind {
            // A target call can hide in the guard condition itself — scan it (so
            // no call site is ever missed, which would be *un*sound: an
            // unchecked call could set the field non-positive).
            self.scan(&f.condition, guards);
            let mut then_guards = guards.to_vec();
            if let Some(g) = guard_gt_field(&f.condition, self.receiver) {
                // Drop the guard if its term is reassigned in this method — its
                // value at the dominated call need not be the guarded one.
                if !self.reassigned.contains(&g.0) {
                    then_guards.push(g);
                }
            }
            self.block(&f.then_block, &then_guards);
            match &f.else_arm {
                Some(HirElse::Block(b)) => self.block(b, guards),
                Some(HirElse::ElseIf(inner)) => self.stmt(inner, guards),
                None => {}
            }
        } else {
            // A non-`if` statement introduces no dominating guard: scan its whole
            // expression tree for target calls under the guards already in force.
            let mut calls = GuardedCalls {
                discharge: self,
                guards,
            };
            walk_hir_stmt(&mut calls, s);
        }
    }

    fn scan(&mut self, e: &HirExpr, guards: &[(Term, u32)]) {
        self.check_call(e, guards);
        let mut calls = GuardedCalls {
            discharge: self,
            guards,
        };
        walk_hir_expr(&mut calls, e);
    }

    fn check_call(&mut self, e: &HirExpr, guards: &[(Term, u32)]) {
        let HirExprKind::Call(c) = &e.kind else {
            return;
        };
        // A same-class method call resolves either as `Method` (virtual table
        // entry) or, for a stdlib helper grafted to a free function, as
        // `Function(fid)` directly — match both.
        let hits = match &c.target {
            HirCallTarget::Function(fid) => *fid == self.target,
            HirCallTarget::Method { class, method } => {
                *class == self.class
                    && resolve_method_fid(self.program, *class, *method) == Some(self.target)
            }
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => false,
        };
        if !hits {
            return;
        }
        self.found = true;
        let ok = c
            .args
            .get(self.arg_pos)
            .is_some_and(|a| self.arg_ge_one(a, guards));
        self.all_ok &= ok;
    }

    fn arg_ge_one(&self, a: &HirExpr, guards: &[(Term, u32)]) -> bool {
        if expr_ge_one(a, PosCtx::new(self.positive, self.body, self.receiver)) {
            return true;
        }
        // Guarded: `a` is a bare param/local proven `a > self.F`, `F` positive.
        match Term::named_by(a) {
            Some(t) => guards
                .iter()
                .any(|(g, f)| *g == t && self.positive.contains(f)),
            None => false,
        }
    }
}

/// A walk that checks every call it meets under one fixed guard set.
struct GuardedCalls<'a, 'p> {
    discharge: &'a mut Discharge<'p>,
    guards: &'a [(Term, u32)],
}

impl HirVisit for GuardedCalls<'_, '_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        self.discharge.check_call(e, self.guards);
        walk_hir_expr(self, e);
    }
}

/// The bare term a guard `q > self.field` / `self.field < q` proves greater than
/// `self.<field>`, as `(q, field)`, or `None`.
fn guard_gt_field(cond: &HirExpr, recv: Option<ParamId>) -> Option<(Term, u32)> {
    let HirExprKind::CmpBinary(b) = &cond.kind else {
        return None;
    };
    let (bare, field_side) = match b.op {
        CmpOp::Greater => (&b.lhs, &b.rhs),
        CmpOp::Less => (&b.rhs, &b.lhs),
        _ => return None,
    };
    let field = match &field_side.kind {
        HirExprKind::Field(fa) if is_self(&fa.receiver, recv) => fa.index,
        _ => return None,
    };
    Term::named_by(bare).map(|t| (t, field))
}

/// Resolve `Method { class, method }` to the callee's `FunctionId`.
///
/// [`HirProgram::resolve_method`] is the one table reading — it answers for
/// every method-bearing definition (class, exception, struct, enum), and a walk
/// that answered for only one of them would drop the call sites declared on the
/// others. Dropping a site is not conservative here: [`Discharge::check_call`]
/// lowers `all_ok` only for the sites it *sees*, so an invisible call passing
/// `0` leaves a `>= 1` floor certified and the bounds check it discharges gone.
///
/// This is the deliberately wider of the two relational method resolutions:
/// the walk here covers every function and lambda in the program, so a call it
/// meets may name a method on any method-bearing definition.
/// `grow_precondition`'s `is_target` resolves through `MethodTable::method`
/// (classes only) instead, because it walks only the class's own methods, whose
/// `Method` targets are that class — where the narrow table is already complete.
fn resolve_method_fid(program: &HirProgram, class: TypeId, method: MethodId) -> Option<FunctionId> {
    program.resolve_method(class, method).map(|f| f.id)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::MethodId;

    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::HirBlock;

    use super::resolve_method_fid;

    /// A program holding one class and one exception, each with a single
    /// method, plus a spare function so the two method ids differ.
    fn fixture() -> (
        HirProgram,
        axle_hir_core::ids::TypeId,
        axle_hir_core::ids::TypeId,
    ) {
        let mut p = HirProgram::new();
        let filler = p.push_function(HirFunction {
            name: "filler".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let class_m = p.push_function(HirFunction {
            name: "Box.grow".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let exc_m = p.push_function(HirFunction {
            name: "Boom.grow".into(),
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        });
        let _ = filler;
        let class = p.push_type(HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![class_m],
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        let exception = p.push_type(HirTypeDef::Exception {
            name: "Boom".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![exc_m],
            span: Span::dummy(),
        });
        (p, class, exception)
    }

    /// The nominal path: a class's method table answers.
    #[test]
    fn test_resolve_method_fid_class_method_resolves_to_its_function() {
        let (p, class, _) = fixture();
        let fid = resolve_method_fid(&p, class, MethodId::new(0));
        assert_eq!(fid.map(|f| p.function(f).name.as_str()), Some("Box.grow"));
    }

    /// An **exception** carries a method table too, and a `Method` call whose
    /// class is one must resolve — a walk that answered only for
    /// `HirTypeDef::Class` returned `None` here, and a call site this discharge
    /// cannot see is a call site whose argument never lowers `all_ok`. That is
    /// the anti-conservative direction: a `>= 1` floor certified from the
    /// visible sites alone, and the bounds check it discharges gone.
    #[test]
    fn test_resolve_method_fid_exception_method_resolves_to_its_function() {
        let (p, _, exception) = fixture();
        let fid = resolve_method_fid(&p, exception, MethodId::new(0));
        assert_eq!(
            fid.map(|f| p.function(f).name.as_str()),
            Some("Boom.grow"),
            "an exception's method table must answer like a class's"
        );
    }

    /// The error case: a method index the table does not carry resolves to
    /// nothing rather than to a neighbouring slot.
    #[test]
    fn test_resolve_method_fid_out_of_range_method_resolves_to_none() {
        let (p, class, _) = fixture();
        assert!(resolve_method_fid(&p, class, MethodId::new(7)).is_none());
    }
}
