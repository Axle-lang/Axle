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
    ArithOp, BitOp, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
    HirProgram, TypeId,
};
use axle_sema_kernel::dataflow::refine_greatest_fixpoint;

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::decompose::is_self;
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::positivity_discharge::all_call_sites_discharge;
use crate::hir_analyses::relational::positivity_local::every_written_value;
use crate::hir_analyses::relational::terms::Term;
use crate::hir_analyses::relational::trace;

/// The `cap >= 1`-style positivity edges verified for `class`'s scalar fields.
/// `candidates` are the constructor's inferred exit relations
/// ([`crate::hir_analyses::relational::invariant::infer`]); a `(κ0, Field(f), c)` with `c <= -1` means the
/// ctor already proved `f >= 1` (the base case, so the constructor's own rebind
/// need not be re-checked here — the difference-bound dataflow validated it,
/// even for `self.cap = initialCap` through a `let initialCap = 16` local).
pub(super) fn positivity_invariants(scope: ClassScope<'_>, candidates: &[InvEdge]) -> Vec<InvEdge> {
    let class = scope.class;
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
        trace::positivity_seeds(class.0, &[], &[]);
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
        field_stays_positive(fields[c], scope, &assumed)
    });
    let kept: Vec<u32> = fields
        .iter()
        .zip(&active)
        .filter(|(_, &on)| on)
        .map(|(&f, _)| f)
        .collect();
    trace::positivity_seeds(class.0, &fields, &kept);
    kept.into_iter()
        .map(|f| (Term::Zero, Term::Field(f), -1))
        .collect()
}

/// `true` when every **non-constructor** rebind of field `f` across the class
/// keeps `f >= 1` under the assumption that every field in `positive` is `>= 1`.
/// The constructor is the base case — the inferred candidate already certifies
/// it — so its own rebind (`self.cap = initialCap`) is not re-checked.
fn field_stays_positive(f: u32, scope: ClassScope<'_>, positive: &HashSet<u32>) -> bool {
    scope
        .fns
        .iter()
        .filter(|m| !matches!(m.kind, HirFunctionKind::Constructor { .. }))
        .all(|m| {
            let mut ok = true;
            for_each_field_rebind(&m.body, |idx, rhs| {
                if idx == f && !rebind_keeps_positive(rhs, m, scope, positive) {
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
    scope: ClassScope<'_>,
    positive: &HashSet<u32>,
) -> bool {
    if expr_ge_one(rhs, PosCtx::new(positive, Some(&method.body))) {
        return true;
    }
    // `self.f = param` — the parameter must be `>= 1` at every call site.
    let HirExprKind::Param(pid) = &rhs.kind else {
        return false;
    };
    // The discharge is worth the completeness of the call-site set it rests on:
    // one unseen caller passing `0` and `cap >= 1` is trusted while `cap == 0` at
    // runtime, eliding an out-of-bounds `keys[h & mask]` read. So the question is
    // asked of `EnumeratedCalls`, which answers it from the *property* — no
    // override, no trait slot, no function value, a whole program in view —
    // rather than from the `__` spelling that a private method happens to carry.
    // A public setter reached only from inside its own class
    // (`StrMap.rehashInto`) therefore discharges, while one a caller could reach
    // from anywhere does not (locked by
    // `relational_positivity_public_setter_uncovered`).
    if !scope.calls.complete(method.id) {
        return false;
    }
    // `params[0]` is `self`, mirrored by call `args[0]`, so parameter `pid`
    // binds call argument `args[pid.0]`.
    all_call_sites_discharge(method.id, pid.0 as usize, positive, scope)
}

/// The class under verification and everything a discharge needs to look outside
/// it: its own methods, the program they sit in, and the answer to "are this
/// method's call sites all of them" (CONV-014 — the four travel together through
/// the whole fixpoint, and two of them are references easy to swap).
#[derive(Clone, Copy)]
pub(super) struct ClassScope<'a> {
    pub(super) class: TypeId,
    pub(super) fns: &'a [&'a HirFunction],
    pub(super) program: &'a HirProgram,
    pub(super) calls: &'a EnumeratedCalls,
}

/// How many local bindings a `>= 1` proof may look through.
///
/// One hop covers the shape that motivates the rule at all — a factor decided in
/// a local and multiplied in (`let factor = 2; … cap * factor`). The budget is
/// named rather than left to the recursion because it is the whole difference
/// between a bounded syntactic sweep and one that can walk a chain of bindings
/// per candidate field, per method, inside a greatest fixpoint.
const MAX_LOCAL_HOPS: u8 = 1;

/// What a `>= 1` proof is allowed to consult, as one group rather than three
/// positionals of which two are easy to swap. Built only through
/// [`PosCtx::new`]: the hop budget is not a caller's to set.
#[derive(Clone, Copy)]
pub(super) struct PosCtx<'a> {
    /// Fields currently assumed `>= 1`.
    positive: &'a HashSet<u32>,
    /// The body whose local writes may be enumerated — `None` where the caller
    /// has no body in hand, which simply means no local is provable.
    body: Option<&'a HirBlock>,
    /// Remaining local hops (see [`MAX_LOCAL_HOPS`]).
    hops: u8,
}

impl<'a> PosCtx<'a> {
    pub(super) fn new(positive: &'a HashSet<u32>, body: Option<&'a HirBlock>) -> Self {
        Self {
            positive,
            body,
            hops: MAX_LOCAL_HOPS,
        }
    }

    /// The context one local hop deeper, or `None` at the budget.
    fn descend(self) -> Option<Self> {
        self.hops.checked_sub(1).map(|hops| Self { hops, ..self })
    }
}

/// A provable `>= 1` lower bound for an expression, given the `positive` fields:
/// a positive literal, `self.<positive field>`, a product of two `>= 1` operands
/// (`cap * 2`), that product after strength reduction (`cap << 1`), or a local
/// every one of whose written values is itself `>= 1`. Anything else is not
/// proven positive.
///
/// The `>= 1` reasoning is in i128 while Axle's `*`/`<<` **wrap** (§6). An
/// overflowing double would make the new capacity negative/huge, so the domain's
/// `cap >= 1` would be false at runtime — but this discharge is consumed only
/// through `mask <= cap - 1 < cap == keys.length`, and that capacity always
/// backs a `malloc(cap)` whose checked size arithmetic (or the allocator on OOM)
/// aborts before any elided `keys[slot]` runs. So a capacity that would overflow
/// is one whose allocation trapped first: the value never reaches an access, and
/// the invariant is exactly as strong as the container's own growth.
pub(super) fn expr_ge_one(e: &HirExpr, ctx: PosCtx<'_>) -> bool {
    match &e.kind {
        HirExprKind::IntLiteral(k) => *k >= 1,
        HirExprKind::Field(fa) if is_self(&fa.receiver) => ctx.positive.contains(&fa.index),
        // `a * b` ≥ 1 when both factors are ≥ 1.
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            expr_ge_one(&b.lhs, ctx) && expr_ge_one(&b.rhs, ctx)
        }
        // `x << k` = `x · 2^k` ≥ `x` ≥ 1 for a positive `x` and a non-negative
        // literal shift.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            expr_ge_one(&b.lhs, ctx) && matches!(&b.rhs.kind, HirExprKind::IntLiteral(k) if *k >= 0)
        }
        // A local is ≥ 1 when every value its body can put in it is — the
        // decided-then-multiplied factor. Costs one hop of the budget, so the
        // recursion cannot chase a chain of bindings.
        HirExprKind::Local(id) => {
            let (Some(body), Some(inner)) = (ctx.body, ctx.descend()) else {
                return false;
            };
            every_written_value(body, id.0, |v| expr_ge_one(v, inner))
        }
        _ => false,
    }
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
