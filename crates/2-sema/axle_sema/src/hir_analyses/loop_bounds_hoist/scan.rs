//! The HIR walkers shared by every loop shape: gather the body's
//! candidate accesses + loop-invariance facts, test a bound's invariance,
//! and flip the proven-safe guards to `Elided`.
//!
//! The for-of and while hoisters differ only in how they recognise the
//! induction variable and its bound; once they have those, the body
//! analysis and the guard rewrite are identical and live here.

use super::keys::{
    array_key, declared_in_body, field_base, is_mutated, place_key, ArrayKey, FieldBase,
};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_stmt,
    HirVisit, HirVisitMut,
};
use axle_hir::{
    refresh_subtree_ids, BoundsCheckPolicy, HirBlock, HirBoundsPrecheck, HirExpr, HirExprKind,
    HirLValue, HirStmt, HirStmtKind, LocalId, NodeIdAllocator,
};
use std::collections::{HashMap, HashSet};

/// Finalise a hoist once the loop shape and bound are validated: keep only
/// the arrays that are loop-invariant and live before the loop, flip their
/// `arr[i]` guards to `Elided`, and return one [`HirBoundsPrecheck`] per
/// safe array (each carrying `bound`), in a deterministic order. Returns an
/// empty vec — and flips nothing — when no array survives.
///
/// Each precheck's `receiver` and `bound` are clones of a body access and the
/// loop bound, so both are re-stamped from `ids` to keep node ids unique
/// program-wide (I-SEMA-5).
pub(super) fn commit_hoist(
    induction: LocalId,
    facts: BodyFacts,
    bound: &HirExpr,
    body: &mut HirBlock,
    ids: &mut NodeIdAllocator,
) -> Vec<HirBoundsPrecheck> {
    let safe: HashSet<ArrayKey> = facts
        .indexed
        .keys()
        .copied()
        .filter(|k| !is_mutated(k, &facts.mutated) && !declared_in_body(k, &facts.declared_in_body))
        .collect();
    if safe.is_empty() {
        return Vec::new();
    }
    flip_guards(induction, &safe, body);

    let mut prechecks: Vec<(ArrayKey, Candidate)> = facts
        .indexed
        .into_iter()
        .filter(|(k, _)| safe.contains(k))
        .collect();
    prechecks.sort_by_key(|(k, _)| match k {
        ArrayKey::Local(id) => (0u8, 0u32, *id),
        ArrayKey::Param(id) => (1u8, 0u32, *id),
        ArrayKey::Field { base, index } => {
            let base_id = match base {
                FieldBase::SelfExpr => 0,
                FieldBase::Local(id) | FieldBase::Param(id) => *id,
            };
            (2u8, base_id, *index)
        }
    });
    prechecks
        .into_iter()
        .map(|(_, candidate)| {
            let Candidate {
                mut receiver,
                len_source,
            } = candidate;
            let mut bound = bound.clone();
            refresh_subtree_ids(&mut receiver, ids);
            refresh_subtree_ids(&mut bound, ids);
            HirBoundsPrecheck {
                receiver,
                bound,
                len_source,
            }
        })
        .collect()
}

/// A candidate array: a representative receiver expression for it, plus where
/// that access read its length from. The length source travels with the
/// receiver so the hoisted precheck reads the *same* source as the guard it
/// subsumes — a precheck loading a header the guard would not have loaded reads
/// whatever precedes the buffer.
pub(super) struct Candidate {
    pub(super) receiver: HirExpr,
    pub(super) len_source: axle_hir::HirLenSource,
}

/// What a scan of a loop body found: arrays indexed by the induction
/// variable (with a representative receiver), arrays whose length may have
/// changed, locals declared in the body, and whether a user call is present.
pub(super) struct BodyFacts {
    pub(super) indexed: HashMap<ArrayKey, Candidate>,
    pub(super) mutated: HashSet<ArrayKey>,
    pub(super) declared_in_body: HashSet<u32>,
    pub(super) has_call: bool,
}

/// Walk `body`, collecting the facts a hoist decision needs about the
/// induction variable `induction`.
pub(super) fn scan_body(induction: axle_hir::LocalId, body: &HirBlock) -> BodyFacts {
    let mut scan = BodyScan {
        induction,
        facts: BodyFacts {
            indexed: HashMap::new(),
            mutated: HashSet::new(),
            declared_in_body: HashSet::new(),
            has_call: false,
        },
    };
    scan.visit_block(body);
    scan.facts
}

/// Flip the guard to `Elided` on every `arr[i]` (read or element store)
/// whose array is in `safe` and whose index is `induction` — the exact
/// accesses [`scan_body`] collected as candidates.
pub(super) fn flip_guards(
    induction: axle_hir::LocalId,
    safe: &HashSet<ArrayKey>,
    body: &mut HirBlock,
) {
    let mut flip = GuardFlipper { induction, safe };
    flip.visit_block(body);
}

/// Whether the loop bound is safe to precheck once at entry: it references
/// no place the body reassigns, reads no memory whose per-iteration mutation
/// the `mutated` set cannot model (an array element, a pointee, or a field
/// whose base `place_key` cannot key), and contains no call. The bound is
/// re-evaluated each iteration, so a bound that can grow past the length the
/// precheck asserted would be a silent out-of-bounds once the per-iteration
/// guard is dropped. The safe direction is to keep the guard.
pub(super) fn bound_is_invariant(bound: &HirExpr, mutated: &HashSet<ArrayKey>) -> bool {
    let mut w = BoundInvariance {
        mutated,
        invariant: true,
    };
    w.visit_expr(bound);
    w.invariant
}

struct BodyScan {
    induction: axle_hir::LocalId,
    facts: BodyFacts,
}

impl BodyScan {
    /// Record `arr[idx]` as a candidate when `idx` is exactly the induction
    /// variable, the receiver is a bare array place, the guard is still
    /// `Checked` (an already-elided access needs no precheck), and the access
    /// names a length the precheck can read.
    ///
    /// The length-source gate is the precondition of the precheck's own
    /// emission (`mem::index::stamped_array_len`), asserted where the candidate
    /// is admitted instead of assumed. Without it the hoist's claim — that it
    /// only ever moves an access whose length it could read — rests on a
    /// *different* fact: [`super::keys::array_key`] refusing a non-`Array`
    /// receiver type, which coincides with the receiver having a stamped length
    /// only because lowering reads both off the same type at the same moment.
    /// `check` does not separate them: `check_index_access` stamps the
    /// conservative `Checked` on a receiver with no length at all, where it is
    /// harmless precisely because codegen emits nothing for it. Two facts that
    /// agree by coincidence are one retyping pass away from disagreeing, and
    /// that disagreement is not a lost optimisation — it is a
    /// `HOISTED_PRECHECK_LENGTH_UNSTAMPED` internal error, the compiler
    /// refusing valid user code. Reading the stamp here makes the hoist's
    /// premise its own.
    fn note_index(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: BoundsCheckPolicy,
        len_source: axle_hir::HirLenSource,
    ) {
        if !matches!(check, BoundsCheckPolicy::Checked) {
            return;
        }
        if matches!(len_source, axle_hir::HirLenSource::Unknown) {
            return;
        }
        if !matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction) {
            return;
        }
        if let Some(key) = array_key(receiver) {
            self.facts.indexed.entry(key).or_insert_with(|| Candidate {
                receiver: receiver.clone(),
                len_source,
            });
        }
    }
}

impl HirVisit for BodyScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.facts.declared_in_body.insert(decl.local.0);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(i) => self.note_index(&i.receiver, &i.idx, i.check, i.len_source),
            // A call that runs user code can reach an array through an
            // alias and reallocate it. A pure builtin / SIMD op cannot
            // (it computes over values), so it is not counted — this is
            // what lets a loop body call `sortKey` / `compare` and still
            // hoist.
            HirExprKind::Call(c) if runs_user_code(&c.target) => self.facts.has_call = true,
            // A concurrency op yields a point where another thread / task
            // could reallocate the array — keep the guard.
            HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::AwaitTimeout(_) => self.facts.has_call = true,
            // `&arr` opens an opaque mutation channel to the array binding.
            HirExprKind::AddrOf(inner) => {
                if let Some(key) = array_key(inner) {
                    self.facts.mutated.insert(key);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                self.facts.mutated.insert(ArrayKey::Local(id.0));
            }
            HirLValue::Param(id) => {
                self.facts.mutated.insert(ArrayKey::Param(id.0));
            }
            // Reassigning a field (`self.data = other`) swaps the array.
            HirLValue::Field {
                receiver, index, ..
            } => {
                if let Some(base) = field_base(receiver) {
                    self.facts.mutated.insert(ArrayKey::Field {
                        base,
                        index: *index,
                    });
                }
            }
            // An element store `arr[i] = v` leaves the length untouched but
            // is itself a candidate access to elide.
            HirLValue::Index {
                receiver,
                idx,
                check,
                idx_signedness: _,
                len_source,
            } => self.note_index(receiver, idx, *check, *len_source),
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Whether a call target runs arbitrary user code (and so could reallocate
/// an array through an alias). Pure builtins and SIMD ops compute over
/// values and never reach the caller's array bindings, so they are safe in
/// a hoisted loop body.
pub(super) fn runs_user_code(target: &axle_hir::HirCallTarget) -> bool {
    use axle_hir::HirCallTarget;
    // Read the effect off the SSOT builtin table rather than the `Builtin`
    // spelling: the append-only `BUILTINS` table means a future builtin that
    // writes caller memory (an array relocation) must reach the "runs user
    // code" branch, or an elided bound turns into an OOB.
    match target {
        HirCallTarget::Builtin(id) => axle_hir::builtins::builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => op.has_side_effect(),
        _ => true,
    }
}

/// Sets `invariant = false` on the first reference to a body-mutated place,
/// a call, or a read of memory whose per-iteration mutation the `mutated`
/// set cannot model, within the loop bound.
struct BoundInvariance<'a> {
    mutated: &'a HashSet<ArrayKey>,
    invariant: bool,
}

impl HirVisit for BoundInvariance<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let touches_mutated = place_key(expr).is_some_and(|key| is_mutated(&key, self.mutated));
        let is_call = matches!(
            expr.kind,
            HirExprKind::Call(_)
                | HirExprKind::Spawn(_)
                | HirExprKind::Await(_)
                | HirExprKind::CoroCreate(_)
                | HirExprKind::AwaitTimeout(_)
        );
        // A read of memory whose per-iteration mutation the `mutated` set does
        // NOT model: an array element (`sizes[0]`) or a pointee (`*p`) — an
        // element / `*p` store leaves the array binding untouched, so it never
        // enters `mutated` yet does change the value read here; and a field
        // whose base `place_key` cannot key (a shared/weak or computed-base
        // field, `self.a.b`, `obj?.f`), whose write `field_base` likewise
        // refuses to record. Treating any of these as invariant would let the
        // bound grow past the prechecked length after the guard is elided — an
        // out-of-bounds access. The safe direction is to keep the guard.
        let reads_untracked_memory = match &expr.kind {
            HirExprKind::Index(_) | HirExprKind::Deref(_) => true,
            HirExprKind::Field(_) | HirExprKind::SafeField(_) => place_key(expr).is_none(),
            _ => false,
        };
        if touches_mutated || is_call || reads_untracked_memory {
            self.invariant = false;
        }
        walk_hir_expr(self, expr);
    }
}

struct GuardFlipper<'a> {
    induction: axle_hir::LocalId,
    safe: &'a HashSet<ArrayKey>,
}

impl GuardFlipper<'_> {
    fn should_elide(&self, receiver: &HirExpr, idx: &HirExpr, check: BoundsCheckPolicy) -> bool {
        matches!(check, BoundsCheckPolicy::Checked)
            && matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction)
            && array_key(receiver).is_some_and(|k| self.safe.contains(&k))
    }
}

impl HirVisitMut for GuardFlipper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            if self.should_elide(&i.receiver, &i.idx, i.check) {
                i.check = BoundsCheckPolicy::Elided;
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            receiver,
            idx,
            check,
            ..
        } = lvalue
        {
            if self.should_elide(receiver, idx, *check) {
                *check = BoundsCheckPolicy::Elided;
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{BuiltinId, HirCallTarget, HirNodeId, HirType, LocalId};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// A dynamic `i32[]` place — the receiver shape [`array_key`] accepts.
    fn array_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A loop body of one statement: `arr[i]` read, guard `Checked`, with the
    /// length source under test. `arr` is `Local(0)`, `i` is `Local(1)`.
    fn body_indexing_by(len_source: axle_hir::HirLenSource) -> HirBlock {
        let access = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(array_local(0)),
                idx: Box::new(local(1)),
                idx_signedness: axle_hir::IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
                len_source,
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(access), Span::dummy())],
            Span::dummy(),
        )
    }

    /// The nominal case: an access whose length codegen can read is a
    /// precheck candidate.
    #[test]
    fn test_note_index_stamped_length_is_a_hoist_candidate() {
        let facts = scan_body(
            LocalId::new(1),
            &body_indexing_by(axle_hir::HirLenSource::Header),
        );
        assert_eq!(facts.indexed.len(), 1);
    }

    /// The gate: an `Unknown` length source is refused even though every other
    /// clause holds (array-typed receiver, `Checked` guard, index is exactly
    /// the induction variable). Hoisting it would stamp a precheck codegen can
    /// only answer with `HOISTED_PRECHECK_LENGTH_UNSTAMPED` — a compiler abort,
    /// not a missed elision. Without the gate this collects a candidate.
    #[test]
    fn test_note_index_unstamped_length_is_not_a_hoist_candidate() {
        let facts = scan_body(
            LocalId::new(1),
            &body_indexing_by(axle_hir::HirLenSource::Unknown),
        );
        assert!(facts.indexed.is_empty());
    }

    /// The same gate on the write path — an element store `arr[i] = v` reaches
    /// [`BodyScan::note_index`] through `visit_lvalue`, and a precheck stamped
    /// off it would fail codegen identically.
    #[test]
    fn test_note_index_unstamped_length_element_store_is_not_a_candidate() {
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(array_local(0)),
                    idx: Box::new(local(1)),
                    idx_signedness: axle_hir::IndexSignedness::default(),
                    check: BoundsCheckPolicy::Checked,
                    len_source: axle_hir::HirLenSource::Unknown,
                },
                value: Box::new(int(7)),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(store), Span::dummy())],
            Span::dummy(),
        );
        assert!(scan_body(LocalId::new(1), &body).indexed.is_empty());
    }

    #[test]
    fn builtin_calls_do_not_disqualify_the_loop() {
        assert!(!runs_user_code(&HirCallTarget::Builtin(BuiltinId::new(0))));
        assert!(runs_user_code(&HirCallTarget::Function(
            axle_hir::FunctionId::new(0)
        )));
    }

    #[test]
    fn bound_referencing_a_mutated_local_is_variant() {
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(2));
        assert!(!bound_is_invariant(&local(2), &mutated));
    }

    #[test]
    fn bound_over_untouched_local_is_invariant() {
        assert!(bound_is_invariant(&local(2), &HashSet::new()));
    }

    #[test]
    fn literal_bound_is_always_invariant() {
        assert!(bound_is_invariant(&int(16), &HashSet::new()));
    }

    /// A bound that reads an array element (`while i < sizes[0]`) is NOT
    /// invariant: an element store `sizes[0] = sizes[0] + 1` never enters the
    /// `mutated` set (it reassigns no binding), yet grows the bound each
    /// iteration. Trusting it would elide `arr[i]`'s guard while `i` climbs
    /// past the prechecked length — an out-of-bounds write.
    #[test]
    fn bound_reading_an_array_element_is_variant() {
        let indexed = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(local(2)),
                idx: Box::new(int(0)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: axle_hir::HirLenSource::Unknown,
            }),
        );
        // Empty `mutated`: the element store is invisible to it, which is
        // exactly why the read itself must disqualify the bound.
        assert!(!bound_is_invariant(&indexed, &HashSet::new()));
    }

    /// A bound that dereferences a pointer (`while i < *p`) is NOT invariant:
    /// a `*p = …` store is not recorded in `mutated`, so the pointee can grow
    /// unseen — same out-of-bounds hazard as the array-element bound.
    #[test]
    fn bound_reading_a_pointee_is_variant() {
        let deref = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Deref(Box::new(local(2))),
        );
        assert!(!bound_is_invariant(&deref, &HashSet::new()));
    }
}
