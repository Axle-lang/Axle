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
//! `>= 1`. `__`-privacy is the enabling contract: a `__`-prefixed method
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
//! already-positive field scaled by a positive literal (`cap * 2`), a
//! value-preserving widening cast of any of those (sema wraps a method argument
//! literal in one), or a parameter whose `>= 1` precondition discharges at
//! *every* call site under the assumed invariant. A field that fails any rebind
//! yields no edge (sound by omission), so a mis-analysis can only *keep* a bounds
//! check, never drop a real one.

use std::collections::HashSet;

use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::ops::{ArithOp, BitOp};
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirBlock;

use axle_sema_kernel::dataflow::refine_greatest_fixpoint;

use super::field_write::{for_each_self_field_write, FieldOwner};
use super::positivity_discharge::all_call_sites_discharge;
use super::positivity_local::every_written_value;
use crate::hir_analyses::callee_lists::CallerLists;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::nonneg_facts::literal_proves_nonneg;
use crate::hir_analyses::relational::domain::decompose::is_self;
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::invariant::InvEdge;
use crate::hir_analyses::relational::trace;

/// The `cap >= 1`-style positivity edges verified for `class`'s scalar fields.
/// `candidates` are the constructor's inferred exit relations
/// ([`crate::hir_analyses::relational::invariant`]); a `(κ0, Field(f), c)` with `c <= -1` means the
/// ctor already proved `f >= 1` (the base case, so the constructor's own rebind
/// need not be re-checked here — the difference-bound dataflow validated it,
/// even for `self.cap = initialCap` through a `let initialCap = 16` local).
pub(crate) fn positivity_invariants(scope: ClassScope<'_>, candidates: &[InvEdge]) -> Vec<InvEdge> {
    let class = scope.class;
    // Positivity candidates: fields the constructor proved `>= 1` at exit.
    // Ordered (not a set) so the kernel can address each by index.
    let mut fields: Vec<FieldIndex> = candidates
        .iter()
        .filter_map(|&(hi, lo, c)| match (hi, lo) {
            (Term::Zero, Term::Field(f)) if c <= -1 => Some(f),
            _ => None,
        })
        .collect();
    fields.sort_unstable();
    fields.dedup();
    if fields.is_empty() {
        trace::positivity_seeds(class, &[], &[]);
        return Vec::new();
    }

    // Assume every candidate positive, then drop any a non-constructor rebind fails
    // to keep `>= 1` — the kernel's greatest-fixpoint descent, which bootstraps the
    // mutual shape a field's discharge may rely on (`cap = cap * 2` is `>= 1` only
    // because `cap` is) that a least fixpoint from "nothing proven" cannot.
    let active = refine_greatest_fixpoint(fields.len(), |c, mask| {
        let assumed: HashSet<FieldIndex> = fields
            .iter()
            .zip(mask)
            .filter(|(_, &on)| on)
            .map(|(&f, _)| f)
            .collect();
        field_stays_positive(fields[c], scope, &assumed)
    });
    let kept: Vec<FieldIndex> = fields
        .iter()
        .zip(&active)
        .filter(|(_, &on)| on)
        .map(|(&f, _)| f)
        .collect();
    trace::positivity_seeds(class, &fields, &kept);
    kept.into_iter()
        .map(|f| (Term::Zero, Term::Field(f), -1))
        .collect()
}

/// `true` when every **non-constructor** rebind of field `f` across the class
/// keeps `f >= 1` under the assumption that every field in `positive` is `>= 1`.
/// The constructor is the base case — the inferred candidate already certifies
/// it — so its own rebind (`self.cap = initialCap`) is not re-checked.
fn field_stays_positive(
    f: FieldIndex,
    scope: ClassScope<'_>,
    positive: &HashSet<FieldIndex>,
) -> bool {
    scope.fns.iter().filter(|m| !m.is_constructor()).all(|m| {
        let mut ok = true;
        let owner = FieldOwner {
            program: scope.program,
            class: scope.class,
        };
        for_each_self_field_write(&m.body, m.receiver_param(), owner, |w| {
            // A read-modify-write (`op=` / `++`) reports no stored value, so
            // it can never be proven `>= 1` — the field loses its floor.
            if w.field == f
                && !w
                    .value
                    .is_some_and(|v| rebind_keeps_positive(v, m, scope, positive))
            {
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
    positive: &HashSet<FieldIndex>,
) -> bool {
    if expr_ge_one(
        rhs,
        PosCtx::new(positive, Some(&method.body), method.receiver_param()),
    ) {
        return true;
    }
    // `self.f = param` — the parameter must be `>= 1` at every call site.
    let HirExprKind::Param(pid) = &rhs.kind else {
        return false;
    };
    // Worth the completeness of the call-site set it rests on: one unseen caller
    // passing `0` would elide an out-of-bounds read. Answered from the *property*,
    // never the `__` spelling, so a reachable public setter fails
    // (locked by `relational_positivity_public_setter_uncovered`).
    if !scope.calls.complete(method.id) {
        return false;
    }
    // `self` is a parameter and a call argument alike, so a parameter binds the
    // argument at its own position.
    all_call_sites_discharge(method.id, pid.index(), positive, scope)
}

/// The class under verification and everything a discharge needs to look outside
/// it: its own methods, the program they sit in, the answer to "are this
/// method's call sites all of them", and the bodies those sites are in. They travel
/// together through the whole fixpoint.
#[derive(Clone, Copy)]
pub(crate) struct ClassScope<'a> {
    pub(crate) class: TypeId,
    pub(crate) fns: &'a [&'a HirFunction],
    pub(crate) program: &'a HirProgram,
    pub(crate) calls: &'a EnumeratedCalls,
    pub(crate) callers: &'a CallerLists,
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
pub(crate) struct PosCtx<'a> {
    /// Fields currently assumed `>= 1`.
    positive: &'a HashSet<FieldIndex>,
    /// The body whose local writes may be enumerated — `None` where the caller
    /// has no body in hand, which simply means no local is provable.
    body: Option<&'a HirBlock>,
    /// The receiver of the body being analysed — a `self.<f>` read is `Field(f)`
    /// only for that parameter.
    receiver: Option<ParamId>,
    /// Remaining local hops (see [`MAX_LOCAL_HOPS`]).
    hops: u8,
}

impl<'a> PosCtx<'a> {
    pub(crate) fn new(
        positive: &'a HashSet<FieldIndex>,
        body: Option<&'a HirBlock>,
        receiver: Option<ParamId>,
    ) -> Self {
        Self {
            positive,
            body,
            receiver,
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
/// A **value-preserving** integer cast is looked through first
/// ([`HirExpr::peel_widening_int_casts`]): sema spells a method argument literal as a
/// widening cast, so `__grow(32)` arrives with its argument as `32 as i64`. Left
/// in place that cast makes `newCap >= 1` undischargeable, the field keeps no
/// floor, and every masked index in the class keeps its check. The peel is sound
/// *for this question* because a widening cast maps each source value to itself,
/// so `x as T >= 1` holds exactly when `x >= 1` does; the same-width `u64 as i64`
/// is not widening (the peel asks `IntKind::fits_in`) and stops the peel, as does
/// a narrowing cast, which can wrap a non-negative operand negative (`300 as
/// i8`). A refused peel only drops the proof, and a dropped proof costs a check —
/// never the reverse, for a lower bound that authorises a masked index.
///
/// The `>= 1` reasoning is in i128 while Axle's `*`/`<<` wrap. An
/// overflowing double would make the new capacity negative/huge, so the domain's
/// `cap >= 1` would be false at runtime — but this discharge is consumed only
/// through `mask <= cap - 1 < cap == keys.length`, and that capacity always
/// backs a `malloc(cap)` whose checked size arithmetic (or the allocator on OOM)
/// aborts before any elided `keys[slot]` runs. So a capacity that would overflow
/// is one whose allocation trapped first: the value never reaches an access, and
/// the invariant is exactly as strong as the container's own growth.
pub(crate) fn expr_ge_one(e: &HirExpr, ctx: PosCtx<'_>) -> bool {
    match &e.peel_widening_int_casts().kind {
        HirExprKind::IntLiteral(k) => *k >= 1,
        HirExprKind::Field(fa) if is_self(&fa.receiver, ctx.receiver) => {
            ctx.positive.contains(&fa.index)
        }
        // `a * b` ≥ 1 when both factors are ≥ 1.
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            expr_ge_one(&b.lhs, ctx) && expr_ge_one(&b.rhs, ctx)
        }
        // `x << k` = `x · 2^k` ≥ `x` ≥ 1 for a positive `x` and a non-negative
        // literal shift.
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            expr_ge_one(&b.lhs, ctx) && literal_proves_nonneg(&b.rhs).is_some()
        }
        // A local is ≥ 1 when every value its body can put in it is — the
        // decided-then-multiplied factor. Costs one hop of the budget, so the
        // recursion cannot chase a chain of bindings.
        HirExprKind::Local(id) => {
            let (Some(body), Some(inner)) = (ctx.body, ctx.descend()) else {
                return false;
            };
            every_written_value(body, *id, |v| expr_ge_one(v, inner))
        }
        _ => false,
    }
}
