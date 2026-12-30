//! The dominated-guard signature algebra for
//! [`crate::hir_analyses::bounds_dom`] — what makes two `arr[i]` accesses
//! carry *the same* bounds guard, and what makes a recorded proof stop
//! holding.
//!
//! # Pipeline role
//!
//! Data and predicates only. The walk that decides *where* a proof is
//! established and *where* it is discharged lives in the parent module and
//! calls in here to reduce a receiver and an index to a [`Sig`], to record
//! or discharge that signature against the live [`Domset`], and to
//! invalidate the set when a binding moves.
//!
//! # Entry / exit invariant
//!
//! [`note_index`] answers [`BoundsCheckPolicy::Elided`] and never `Checked`,
//! and only for an access whose signature is *already* in the set — one an
//! earlier access on the same path guarded with the identical predicate
//! against the identical length. Any access it cannot match keeps the
//! conservative guard.
//!
//! The length comes from the stamped [`HirLenSource`], the very field codegen
//! dispatches its guard on, so "same length" is read rather than re-derived
//! (CONV-001) — and the two sources it recognises make *different* signatures,
//! because they emit different predicates.
//!
//! A `Const(n)` guard is `icmp uge idx, n`. The base pointer appears in the
//! GEP and **not in the predicate**, so the signature does not name it: an
//! earlier `a[i]` guarded against `n` covers a later `b[i]` against the same
//! `n`, whatever `a` and `b` are. That is not a new proof — it is the same
//! comparison of the same two values — and it is what makes the
//! struct-of-arrays shape (one index, a row of same-capacity buffers) cost one
//! guard instead of one per array.
//!
//! A `Header` guard is `icmp uge idx, load(base + ARRAY_LEN_OFFSET)`, so the base *is* part of
//! the predicate and the signature carries it. The two sites read the same word
//! because the base place is identical and no path between them may rewrite it
//! (a binding, field or deref write, an `&`, or any call clears the set), and
//! because a buffer's header length is written only by the allocation that
//! produced it, which rebinds the place.

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::ops::{ArithOp, UnaryOp};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::ScalarSignedness;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_kernel::scope::ScopeStack;

/// File this pass's verdict for one access.
///
/// A local helper rather than a `Decision` literal at each site: three of the
/// four fields are the same every time, and a nine-line struct at a `return`
/// buries the control flow it is reporting on.
fn note(node: HirNodeId, outcome: Outcome, detail: &'static str) {
    record(move || Decision {
        pass: "bounds_dom",
        function: None,
        node: Some(node),
        subject: Subject::BoundsCheck,
        outcome,
        detail: detail.to_string(),
    });
}

/// The dominator set live on the evaluation path currently walked — a set
/// of `(base, index)` signatures each already guarded by an earlier
/// access. Wraps the kernel's [`ScopeStack`] as a plain set (`V = ()`, its
/// set-shaped-consumer convention, shared with
/// `hir_builder::null_scope::NullScope`).
///
/// The frame stack is the **branch bracket**: [`ScopeStack::push`] before a
/// conditional body and [`ScopeStack::pop`] after it. A proof established
/// *inside* the body lands in the pushed frame and dies at the pop (the
/// body may not have run); a proof established *before* the branch sits in
/// an outer frame and survives it (it ran unconditionally, so it still
/// dominates everything after the join). Invalidation deliberately runs the
/// other way — [`clear_all`] sweeps **every** frame, so a write inside a
/// branch body also drops the outer proofs it invalidates and the pop
/// cannot resurrect them. That asymmetry is what makes the pop a sound
/// merge instead of a guess.
pub(crate) type Domset = ScopeStack<Sig, ()>;

/// Drop every proof, across every frame — the barrier / invalidation
/// primitive.
///
/// The sweep must reach the outer frames, not just the innermost one: the
/// proof that would go stale may have been established before the branch
/// whose body performs the invalidating write, and leaving it live past the
/// join is exactly the missed-invalidation shape that turns into an
/// out-of-bounds access with no trap. [`ScopeStack::remove_all`] clears one
/// key and a top-frame-only clear reaches one frame, so neither serves;
/// `retain` keeping nothing is the shape that does.
pub(crate) fn clear_all(seen: &mut Domset) {
    seen.retain(|_, _| false);
}

/// Drop every proof that reads `local` — the targeted form of
/// [`clear_all`] for a `let` that rebinds exactly one binding. A signature
/// naming `local` denotes a different value after the rebinding; every
/// other signature is untouched.
pub(crate) fn drop_proofs_reading(seen: &mut Domset, local: LocalId) {
    seen.retain(|sig, _| !sig.reads_local(local));
}

/// Record an `arr[i]` access in the dominator set, or elide its guard when
/// an identical access already dominates it. Only participates when the
/// receiver's length source is stamped (a compile-time length or the array
/// header, so the guard length is the same at both sites) and both the base
/// place and the index reduce to a stable signature. A first `Checked` occurrence is inserted and left as-is; a
/// later `Checked` duplicate is answered `Elided`, the verdict the caller
/// writes through the access's door.
///
/// An `Elided` first occurrence dominates nothing: it emits no predicate,
/// so there is nothing for a later access to stand behind. The policy alone
/// does not say *why* the guard is gone — a proof from lowering, or the
/// programmer's word in an `unsafe { getUnchecked(a, i) }` — and only the
/// first of those would have been safe to inherit. Seeding from it would
/// let an unchecked access disarm the guard of a plain `a[i]` below it.
#[must_use]
pub(crate) fn note_index(
    seen: &mut Domset,
    receiver: &HirExpr,
    idx: &HirExpr,
    len_source: HirLenSource,
    check: BoundsCheckPolicy,
) -> Option<Stamped<BoundsCheckPolicy>> {
    // The receiver anchors the verdict to a node a reader can find: an access
    // is reached from an expression and from an assignment target, and only
    // the receiver is an addressable HIR node on both paths.
    let node = receiver.id;
    if matches!(len_source, HirLenSource::Unknown) {
        // Codegen emits no guard at all for this receiver, so there is no
        // predicate for a dominator to stand in for.
        note(
            node,
            Outcome::Declined(Blocker::NoRecognisedLengthAccessor),
            "receiver has no element count codegen guards against",
        );
        return None;
    }
    let Some(sig) = Sig::of(receiver, idx, len_source) else {
        note(
            node,
            Outcome::Declined(Blocker::NoUpperRelation),
            "access is not a bare `base[index]` this walk can key on",
        );
        return None;
    };
    if seen.contains(&sig) {
        if !matches!(check, BoundsCheckPolicy::Checked) {
            return None;
        }
        note(
            node,
            Outcome::Applied(Reason::DominatingGuard),
            "an identical access dominates this one",
        );
        return Some(Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::BoundsDom,
            Reason::DominatingGuard,
        ));
    }
    if matches!(check, BoundsCheckPolicy::Checked) {
        // The first of its signature: nothing dominates it, so it carries the
        // check the later ones will not need.
        note(
            node,
            Outcome::Declined(Blocker::NoUpperRelation),
            "first access of its signature — nothing dominates it",
        );
        seen.insert(sig, ());
    } else {
        note(
            node,
            Outcome::Declined(Blocker::NoUpperRelation),
            "an elided access emits no predicate, so it dominates nothing",
        );
    }
    None
}

/// `true` when a write to `lv` can change a tracked base pointer or index
/// value. A binding write (`Local`/`Param`) or a store through a
/// `Field`/`Deref` place invalidates; an `Index` element store does not
/// (base pointer, index, and const length all unchanged).
pub(crate) fn target_invalidates(lv: &HirLValue) -> bool {
    matches!(
        lv,
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Field { .. } | HirLValue::Deref(_)
    )
}

/// A dominated-guard signature — the *predicate* codegen emits, in the terms
/// that decide it. Two accesses share a signature only when the second's guard
/// would be the identical comparison of the identical values as the first's.
///
/// The two variants are the two guard shapes, and they differ in whether the
/// base pointer is one of those values (see the module doc).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Sig {
    /// `icmp uge index, n` — no base, because the predicate names none.
    ConstLen { n: u64, index: Idx },
    /// `icmp uge index, load(base + ARRAY_LEN_OFFSET)`.
    HeaderLen { base: Base, index: Idx },
}

impl Sig {
    /// The signature of one access, or `None` when the receiver has no length
    /// codegen guards against, or when either half is a shape this walk cannot
    /// key on.
    fn of(receiver: &HirExpr, idx: &HirExpr, len_source: HirLenSource) -> Option<Sig> {
        let index = idx_of(idx)?;
        match len_source {
            HirLenSource::Const(n) => Some(Sig::ConstLen { n, index }),
            HirLenSource::Header => Some(Sig::HeaderLen {
                base: base_of(receiver)?,
                index,
            }),
            HirLenSource::Unknown => None,
        }
    }

    /// `true` when any value the signature names reads `local`, so a rebinding
    /// of `local` changes what this signature denotes.
    fn reads_local(&self, local: LocalId) -> bool {
        match self {
            Sig::ConstLen { index, .. } => index.reads_local(local),
            Sig::HeaderLen { base, index } => base.reads_local(local) || index.reads_local(local),
        }
    }
}

/// The addressable base of an index receiver — a binding, `self`, or a
/// field projection of one. `SafeField` is excluded: a null-guarded
/// receiver need not resolve to the same pointer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Base {
    Local(LocalId),
    Param(ParamId),
    SelfExpr,
    Field {
        origin: TypeId,
        index: FieldIndex,
        recv: Box<Base>,
    },
}

impl Base {
    /// `true` when the base place is rooted at `local`.
    fn reads_local(&self, local: LocalId) -> bool {
        match self {
            Base::Local(id) => *id == local,
            Base::Param(_) | Base::SelfExpr => false,
            Base::Field { recv, .. } => recv.reads_local(local),
        }
    }
}

/// A stable index expression — pure reads and arithmetic over bindings and
/// literals. Any impure or unmodelled shape (a call, a nested store) yields
/// `None` and is never tracked, so a signature's value cannot shift between
/// two accesses that share it (barring a reassignment, which clears the set).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Idx {
    Lit(i128),
    Local(LocalId),
    Param(ParamId),
    Neg(Box<Idx>),
    Arith {
        op: ArithOp,
        lhs: Box<Idx>,
        rhs: Box<Idx>,
    },
    /// An integer cast — `v as i64`, the shape a loaded element takes on
    /// its way to an index. Keyed by the target width and signedness
    /// rather than the `HirType` (which is `PartialEq`-only, so it cannot
    /// be a map key), because those two are what decide the cast's value
    /// function.
    ///
    /// Injectivity is not required and not claimed: a signature only has
    /// to be *deterministic*, so that two occurrences over an unchanged
    /// source denote one value. A narrowing cast qualifies on that test
    /// exactly as a widening one does. What guarantees the source is
    /// unchanged is the pass's own invalidation, which clears the
    /// dominator set on any write or barrier — so no leaf of this tree can
    /// move while the key survives.
    Cast {
        bits: u32,
        signed: bool,
        inner: Box<Idx>,
    },
}

impl Idx {
    /// `true` when any leaf of the index tree reads `local`.
    fn reads_local(&self, local: LocalId) -> bool {
        match self {
            Idx::Lit(_) | Idx::Param(_) => false,
            Idx::Local(id) => *id == local,
            Idx::Neg(inner) | Idx::Cast { inner, .. } => inner.reads_local(local),
            Idx::Arith { lhs, rhs, .. } => lhs.reads_local(local) || rhs.reads_local(local),
        }
    }
}

/// Reduce an index receiver to its base place, or `None` when it is not a
/// pure addressable projection.
fn base_of(e: &HirExpr) -> Option<Base> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Base::Local(*id)),
        HirExprKind::Param(id) => Some(Base::Param(*id)),
        HirExprKind::SelfExpr => Some(Base::SelfExpr),
        HirExprKind::Field(f) => base_of(&f.receiver).map(|recv| Base::Field {
            origin: f.origin,
            index: f.index,
            recv: Box::new(recv),
        }),
        _ => None,
    }
}

/// Reduce an index expression to a stable signature, or `None` when it
/// reads through anything the pass cannot prove side-effect-free.
fn idx_of(e: &HirExpr) -> Option<Idx> {
    match &e.kind {
        HirExprKind::IntLiteral(n) => Some(Idx::Lit(*n)),
        HirExprKind::Local(id) => Some(Idx::Local(*id)),
        HirExprKind::Param(id) => Some(Idx::Param(*id)),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            idx_of(&u.operand).map(|x| Idx::Neg(Box::new(x)))
        }
        HirExprKind::ArithBinary(b) => {
            let lhs = idx_of(&b.lhs)?;
            let rhs = idx_of(&b.rhs)?;
            Some(Idx::Arith {
                op: b.op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        }
        // `arr[v as i64]` — the shape an element loaded as a narrower
        // integer takes on its way to an index. Without this the whole
        // access is unkeyed, so a dominating guard over the very same cast
        // carries nothing and the second access re-tests it.
        HirExprKind::Cast(c) => {
            let bits = c.to.int_bit_width()?;
            let inner = idx_of(&c.expr)?;
            Some(Idx::Cast {
                bits,
                signed: matches!(c.signedness, ScalarSignedness::Signed),
                inner: Box::new(inner),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(base: u32, index: u32) -> Sig {
        Sig::HeaderLen {
            base: Base::Local(LocalId::new(base)),
            index: Idx::Local(LocalId::new(index)),
        }
    }

    /// Direct adapter-level lock on the `Domset` = `ScopeStack<Sig, ()>`
    /// mapping: a proof inserted, then the barrier's full clear, must be
    /// gone. A missed clear here is the out-of-bounds hazard the whole
    /// pass exists to avoid.
    #[test]
    fn test_clear_all_drops_an_established_proof() {
        let s = sig(0, 1);
        let mut seen = Domset::new();
        seen.insert(s.clone(), ());
        assert!(seen.contains(&s), "the proof is visible before the barrier");
        clear_all(&mut seen);
        assert!(
            !seen.contains(&s),
            "the barrier clear must drop the proof entirely"
        );
    }

    /// The clear must sweep every frame, not the innermost one: an
    /// invalidating write inside a branch body has to kill the proof the
    /// enclosing region established, or the pop would resurrect a stale
    /// dominator — a missed-invalidation out-of-bounds read.
    #[test]
    fn test_clear_all_reaches_an_outer_frame_too() {
        let outer = sig(0, 1);
        let inner = sig(2, 3);
        let mut seen = Domset::new();
        seen.insert(outer.clone(), ());
        seen.push();
        seen.insert(inner.clone(), ());
        clear_all(&mut seen);
        assert!(
            !seen.contains(&outer),
            "an outer-frame proof must not survive the clear"
        );
        assert!(
            !seen.contains(&inner),
            "the inner-frame proof must not survive the clear either"
        );
    }

    /// Popping a branch frame drops what the branch proved (the branch may
    /// not run) and keeps what the enclosing region proved (it did run).
    #[test]
    fn test_branch_frame_pop_keeps_the_outer_proof_and_drops_the_inner() {
        let outer = sig(0, 1);
        let inner = sig(0, 2);
        let mut seen = Domset::new();
        seen.insert(outer.clone(), ());
        seen.push();
        seen.insert(inner.clone(), ());
        assert!(seen.contains(&outer), "the outer proof is visible inside");
        seen.pop();
        assert!(seen.contains(&outer), "an unconditional proof survives");
        assert!(
            !seen.contains(&inner),
            "a proof established inside the branch must not escape it"
        );
    }

    /// A rebinding drops exactly the proofs that read the rebound local —
    /// through the base place and through the index alike — and nothing else.
    #[test]
    fn test_drop_proofs_reading_drops_only_the_signatures_naming_the_local() {
        let by_index = sig(0, 1);
        let by_base = sig(1, 2);
        let unrelated = sig(3, 4);
        let mut seen = Domset::new();
        seen.insert(by_index.clone(), ());
        seen.insert(by_base.clone(), ());
        seen.insert(unrelated.clone(), ());
        drop_proofs_reading(&mut seen, LocalId::new(1));
        assert!(
            !seen.contains(&by_index),
            "a proof whose index reads the rebound local is dropped"
        );
        assert!(
            !seen.contains(&by_base),
            "a proof whose base is the rebound local is dropped"
        );
        assert!(
            seen.contains(&unrelated),
            "an unrelated proof is left alone"
        );
    }

    /// A nested index tree is searched to its leaves: `arr[-(i + 2)]` reads
    /// `i`, so rebinding `i` must drop it.
    #[test]
    fn test_drop_proofs_reading_searches_a_nested_index_tree() {
        let nested = Sig::HeaderLen {
            base: Base::Local(LocalId::new(0)),
            index: Idx::Neg(Box::new(Idx::Arith {
                op: ArithOp::Add,
                lhs: Box::new(Idx::Local(LocalId::new(1))),
                rhs: Box::new(Idx::Lit(2)),
            })),
        };
        let mut seen = Domset::new();
        seen.insert(nested.clone(), ());
        drop_proofs_reading(&mut seen, LocalId::new(9));
        assert!(seen.contains(&nested), "an unrelated rebinding keeps it");
        drop_proofs_reading(&mut seen, LocalId::new(1));
        assert!(
            !seen.contains(&nested),
            "the rebinding of a leaf drops the whole signature"
        );
    }
}
