//! Interprocedural field-positivity invariants — the `cap >= 1` tier.
//!
//! A masked container index `slot = h & self.mask` lies in `[0, mask]` only when
//! `mask >= 0`. The read path proves it locally (`while (probed < self.cap)`
//! gives `cap >= 1`), but the write path (`put` / `__insertRaw`) probes under
//! `while (true)` with no capacity guard, so `cap >= 1` has to be a **class
//! invariant**. It is — the constructor sets `cap` to a positive literal and the
//! only rebind, `__rehashInto(newCap)`, is always called with `newCap >= 1` —
//! but the per-method verifier ([`crate::hir_analyses::relational::invariant`]) drops it because `newCap`
//! is an unconstrained parameter *seen from inside `__rehashInto`*.
//!
//! This module recovers it by an **assume-guarantee fixpoint with argument
//! preconditions**: assume `cap >= 1` at every method entry, then discharge, at
//! every call site, that the argument bound to the rebinding parameter is itself
//! `>= 1`. `__`-privacy (E0519) is the enabling contract: a `__`-prefixed method
//! is unreachable from outside its class, so **every** call site is one of the
//! class's own methods and is enumerated here — an external `map.__rehashInto(0)`
//! cannot exist.
//!
//! Only `cap >= 1` (a `Field ≥ 1` edge over κ0) is produced; `mask >= 0` follows
//! from it plus the already-verified relational `mask == cap - 1`, so `mask` is
//! not proven positive here.
//!
//! # Soundness
//! The constructor establishes `cap >= 1` unconditionally (the base case); a
//! rebind is accepted only when its RHS is a positive literal, an
//! already-positive field scaled by a positive literal (`cap * 2`), or a
//! parameter whose `>= 1` precondition discharges at *every* call site under the
//! assumed invariant. A field that fails any rebind yields no edge (sound by
//! omission), so a mis-analysis can only *keep* a bounds check, never drop a
//! real one.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, BitOp, CmpOp, FunctionId, HirBlock, HirCallTarget, HirElse, HirExpr, HirExprKind,
    HirFunction, HirFunctionKind, HirLValue, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
    MethodId, TypeId,
};
use axle_sema_kernel::dataflow::refine_greatest_fixpoint;

use crate::hir_analyses::relational::decompose::is_self;
use crate::hir_analyses::relational::extract::reassigned_terms;
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::terms::Term;

/// The `cap >= 1`-style positivity edges verified for `class`'s scalar fields.
/// `candidates` are the constructor's inferred exit relations
/// ([`crate::hir_analyses::relational::invariant::infer`]); a `(κ0, Field(f), c)` with `c <= -1` means the
/// ctor already proved `f >= 1` (the base case, so the constructor's own rebind
/// need not be re-checked here — the difference-bound dataflow validated it,
/// even for `self.cap = initialCap` through a `let initialCap = 16` local).
pub(super) fn positivity_invariants(
    class: TypeId,
    fns: &[&HirFunction],
    program: &HirProgram,
    candidates: &[InvEdge],
) -> Vec<InvEdge> {
    // Positivity candidates: fields the constructor proved `>= 1` at exit.
    // Ordered (not a set) so the kernel can address each by index.
    let mut fields: Vec<u32> = candidates
        .iter()
        .filter_map(|&(hi, lo, c)| match (hi, lo) {
            (Term::Zero, Term::Field(f)) if c <= -1 => Some(f),
            _ => None,
        })
        .collect();
    fields.sort_unstable();
    fields.dedup();
    if fields.is_empty() {
        return Vec::new();
    }

    // Assume every candidate positive, then drop any a non-constructor rebind
    // fails to keep `>= 1` — the kernel's greatest-fixpoint descent. A field's
    // discharge may rely on *another* candidate's positivity (`cap = cap * 2` is
    // `>= 1` only because `cap` is), which is exactly the mutual shape a least
    // fixpoint from "nothing proven" cannot bootstrap. The per-candidate form is
    // right here: deciding one field is independent of deciding the others.
    let active = refine_greatest_fixpoint(fields.len(), |c, mask| {
        let assumed: HashSet<u32> = fields
            .iter()
            .zip(mask)
            .filter(|(_, &on)| on)
            .map(|(&f, _)| f)
            .collect();
        field_stays_positive(fields[c], fns, program, class, &assumed)
    });
    fields
        .iter()
        .zip(&active)
        .filter(|(_, &on)| on)
        .map(|(&f, _)| (Term::Zero, Term::Field(f), -1))
        .collect()
}

/// `true` when every **non-constructor** rebind of field `f` across the class
/// keeps `f >= 1` under the assumption that every field in `positive` is `>= 1`.
/// The constructor is the base case — the inferred candidate already certifies
/// it — so its own rebind (`self.cap = initialCap`) is not re-checked.
fn field_stays_positive(
    f: u32,
    fns: &[&HirFunction],
    program: &HirProgram,
    class: TypeId,
    positive: &HashSet<u32>,
) -> bool {
    fns.iter()
        .filter(|m| !matches!(m.kind, HirFunctionKind::Constructor { .. }))
        .all(|m| {
            let mut ok = true;
            for_each_field_rebind(&m.body, |idx, rhs| {
                if idx == f && !rebind_keeps_positive(rhs, m, fns, program, class, positive) {
                    ok = false;
                }
            });
            ok
        })
}

/// `true` when the RHS of `self.f = rhs` is provably `>= 1`: a positive literal,
/// an already-positive field expression (`self.cap * 2`), or a parameter whose
/// `>= 1` precondition discharges at every call site of the enclosing method.
fn rebind_keeps_positive(
    rhs: &HirExpr,
    method: &HirFunction,
    fns: &[&HirFunction],
    program: &HirProgram,
    class: TypeId,
    positive: &HashSet<u32>,
) -> bool {
    if expr_ge_one(rhs, positive) {
        return true;
    }
    // `self.f = param` — the parameter must be `>= 1` at every call site.
    let HirExprKind::Param(pid) = &rhs.kind else {
        return false;
    };
    // The `all_call_sites_discharge` enumeration is complete **only** for a
    // `__`-private method: E0519 forbids any caller outside the class, so the
    // class's own methods are the whole call-site set. A *public* setter can be
    // called from anywhere with any argument (`r.resize(0)` in `main`) — call
    // sites the intra-class scan never sees — so its `param >= 1` discharge is
    // unsound and `cap >= 1` would be trusted while `cap == 0` at runtime, eliding
    // an out-of-bounds `keys[h & mask]` read. Enforce the privacy the discharge
    // assumes (locked by `relational_positivity_public_setter_uncovered`).
    if !method.is_private() {
        return false;
    }
    // `params[0]` is `self`, mirrored by call `args[0]`, so parameter `pid`
    // binds call argument `args[pid.0]`.
    all_call_sites_discharge(method.id, pid.0 as usize, positive, fns, program, class)
}

/// A provable `>= 1` lower bound for an expression, given the `positive` fields:
/// a positive literal, `self.<positive field>`, a product of two `>= 1` operands
/// (`cap * 2`), or that product after strength reduction (`cap << 1`). Anything
/// else is not proven positive.
///
/// The `>= 1` reasoning is in i128 while Axle's `*`/`<<` **wrap** (§6). An
/// overflowing double would make the new capacity negative/huge, so the domain's
/// `cap >= 1` would be false at runtime — but this discharge is consumed only
/// through `mask <= cap - 1 < cap == keys.length`, and that capacity always
/// backs a `malloc(cap)` whose checked size arithmetic (or the allocator on OOM)
/// aborts before any elided `keys[slot]` runs. So a capacity that would overflow
/// is one whose allocation trapped first: the value never reaches an access, and
/// the invariant is exactly as strong as the container's own growth.
fn expr_ge_one(e: &HirExpr, positive: &HashSet<u32>) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(k) => *k >= 1,
        HirExprKind::Field(fa) if is_self(&fa.receiver) => positive.contains(&fa.index),
        // `a * b` ≥ 1 when both factors are ≥ 1.
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            expr_ge_one(&b.lhs, positive) && expr_ge_one(&b.rhs, positive)
        }
        // `x << k` = `x · 2^k` ≥ `x` ≥ 1 for a positive `x` and a non-negative
        // literal shift.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            expr_ge_one(&b.lhs, positive)
                && matches!(&b.rhs.kind, HirExprKind::IntLiteral(k) if *k >= 0)
        }
        _ => false,
    }
}

/// `true` when method `target` is called at least once within the class and
/// *every* call passes an argument `>= 1` in position `arg_pos`. An argument is
/// `>= 1` when it is locally provable ([`expr_ge_one`]) **or** it is a bare
/// param/local dominated by a guard `arg > self.<positive field>` — since
/// `arg > F` and `F >= 0` give `arg >= 1`. That guarded case is the
/// `reserve(capacity)` → `if (capacity > self.cap) { __growTo(capacity) }`
/// shape. `__`-privacy (E0519) makes the class's own methods the complete
/// call-site set, so a discharge here holds program-wide; an unreachable helper
/// (no call site) certifies nothing → `false`.
fn all_call_sites_discharge(
    target: FunctionId,
    arg_pos: usize,
    positive: &HashSet<u32>,
    fns: &[&HirFunction],
    program: &HirProgram,
    class: TypeId,
) -> bool {
    let mut d = Discharge {
        target,
        arg_pos,
        positive,
        program,
        class,
        reassigned: HashSet::new(),
        found: false,
        all_ok: true,
    };
    for m in fns {
        // A guard `q > self.F` is trustworthy only if `q` is not reassigned in
        // this method (Axle allows reassigning a non-`mut` param).
        d.reassigned = reassigned_terms(&m.body);
        d.block(&m.body, &[]);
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
    /// `Local`/`Param` terms reassigned in the method currently being walked —
    /// a guard naming one of them is not carried to a dominated call.
    reassigned: HashSet<Term>,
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
            if let Some(g) = guard_gt_field(&f.condition) {
                // Drop the guard if its term is reassigned in this method — its
                // value at the dominated call would no longer be the guarded one.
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
            struct S<'a, 'p> {
                d: &'a mut Discharge<'p>,
                guards: &'a [(Term, u32)],
            }
            impl HirVisit for S<'_, '_> {
                fn visit_expr(&mut self, e: &HirExpr) {
                    self.d.check_call(e, self.guards);
                    walk_hir_expr(self, e);
                }
            }
            let mut s2 = S { d: self, guards };
            walk_hir_stmt(&mut s2, s);
        }
    }

    fn scan(&mut self, e: &HirExpr, guards: &[(Term, u32)]) {
        self.check_call(e, guards);
        struct S<'a, 'p> {
            d: &'a mut Discharge<'p>,
            guards: &'a [(Term, u32)],
        }
        impl HirVisit for S<'_, '_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                self.d.check_call(e, self.guards);
                walk_hir_expr(self, e);
            }
        }
        let mut s2 = S { d: self, guards };
        walk_hir_expr(&mut s2, e);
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
            _ => false,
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
        if expr_ge_one(a, self.positive) {
            return true;
        }
        // Guarded: `a` is a bare param/local proven `a > self.F`, `F` positive.
        match bare_term(a) {
            Some(t) => guards
                .iter()
                .any(|(g, f)| *g == t && self.positive.contains(f)),
            None => false,
        }
    }
}

/// The bare term a guard `q > self.field` / `self.field < q` proves greater than
/// `self.<field>`, as `(q, field)`, or `None`.
fn guard_gt_field(cond: &HirExpr) -> Option<(Term, u32)> {
    let HirExprKind::CmpBinary(b) = &cond.kind else {
        return None;
    };
    let (bare, field_side) = match b.op {
        CmpOp::Greater => (&b.lhs, &b.rhs),
        CmpOp::Less => (&b.rhs, &b.lhs),
        _ => return None,
    };
    let field = match &field_side.kind {
        HirExprKind::Field(fa) if is_self(&fa.receiver) => fa.index,
        _ => return None,
    };
    bare_term(bare).map(|t| (t, field))
}

/// A bare `Local` / `Param` read as a difference-domain term.
fn bare_term(e: &HirExpr) -> Option<Term> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        _ => None,
    }
}

/// Resolve `Method { class, method }` to the callee's `FunctionId` via the
/// class's method table — `None` for another class or an unresolved id.
fn resolve_method_fid(program: &HirProgram, class: TypeId, method: MethodId) -> Option<FunctionId> {
    program.types.iter().find_map(|(id, def)| match def {
        HirTypeDef::Class { methods, .. } if *id == class => {
            methods.get(method.0 as usize).copied()
        }
        _ => None,
    })
}

/// Invoke `f(field_index, rhs)` for every `self.<field_index> = rhs` rebind in
/// `body` (a plain store to a self field; an element store `self.buf[i] = v` is
/// not a rebind and is skipped).
fn for_each_field_rebind(body: &HirBlock, mut f: impl FnMut(u32, &HirExpr)) {
    struct W<F> {
        f: F,
    }
    impl<F: FnMut(u32, &HirExpr)> HirVisit for W<F> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Field {
                    receiver, index, ..
                } = &a.target
                {
                    if is_self(receiver) {
                        (self.f)(*index, &a.value);
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W { f: &mut f };
    for stmt in &body.stmts {
        walk_hir_stmt(&mut w, stmt);
    }
    if let Some(result) = &body.result {
        w.visit_expr(result);
    }
}
