//! Reclaim emission — splice a cleanup of the old field value before each
//! eligible `receiver.field = V` store.
//!
//! Rides the `HirStmtRewrite` walk (the same ins-before-store mechanism as
//! `element_ownership`'s element reclaim): on an eligible field-assignment
//! statement, the old value's cleanup statement — the exact shape the
//! destructor emits, built via [`field_cleanup_stmt_with_receiver`] on a
//! fresh-node-id clone of the store's receiver — is pushed into the output
//! before the store itself.
//!
//! The receiver is re-read for the reclaim, so it must be a **pure place**
//! (no call / side effect); an impure receiver is skipped (leak-safe)
//! rather than double-evaluated.

use std::collections::HashSet;

use axle_hir::visitor;
use axle_hir::visitor::{
    walk_block_rewrite, walk_hir_stmt, walk_stmt_rewrite, HirStmtRewrite, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, NodeIdAllocator,
};
use axle_sema_kernel::ownership::Claim;

use super::ctor;
use super::eligibility::FieldPlan;
use super::ledger::{Accounting, Decline, Displaced, Verdict};
use crate::hir_builder::synth_dtor::field_cleanup::{field_cleanup_stmt_with_receiver, OwnedField};

/// Insert the reclaim before every eligible owned-field reassignment in
/// every non-native, non-destructor function.
pub(super) fn rewrite_program(program: &mut HirProgram, plan: &FieldPlan) {
    let mut ids = program.take_node_id_allocator();
    // `ctor_inline` splices a container's constructor body — `p.field = new
    // Child(..)` — at the `let p = new C(..)` site, so those init stores are
    // no longer inside a `Constructor` function and the skip above cannot see
    // them. Recover the same guarantee below by skipping the FIRST store to
    // each inlined-container field (its initialisation), keyed off the alloc
    // sites `ctor_inline` recorded.
    let inlined_sites = program.inlined_ctor_sites.clone();
    for f in program.functions.iter_mut() {
        // A destructor already releases `self`'s fields at teardown; a
        // reclaim there would double-free. Native shims carry no HIR body.
        if f.is_native || matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        // A constructor's field stores are the one place the slot's prior
        // content is not guaranteed valid: before the first store it holds
        // whatever `zero_init` left, and an elided memset leaves garbage. So
        // the general walk stays out of a ctor, and `ctor_restores` handles
        // it under the one rule that needs no such guarantee — see there.
        // One registry per function, shared by both emission paths below: they
        // are mutually exclusive on `f.kind`, and filing against one registry
        // is what would say so if that ever stopped being true.
        let mut acct = Accounting::new();
        if matches!(f.kind, HirFunctionKind::Constructor { .. }) {
            ctor::restores(&mut f.body, plan, &mut ids, &mut acct);
        } else {
            let mut emitter = Emitter {
                plan,
                ids: &mut ids,
                inlined_container_locals: inlined_container_locals(&f.body, &inlined_sites),
                field_initialized: HashSet::new(),
                acct: &mut acct,
            };
            emitter.rewrite_block(&mut f.body);
        }
        acct.finish();
        // Every field store either carries a reclaim or carries the reason it
        // does not. A store left in neither state is one this pass saw and
        // reached no conclusion about — the shape a forgotten clause makes, and
        // the one that reads at every call site exactly like a deliberate leak.
        debug_assert_eq!(
            acct.unaccounted(),
            0,
            "field store with no verdict in {}",
            f.name
        );
    }
    program.restore_node_id_allocator(ids);
}

/// Local slots bound by a `let` whose init is an allocation `ctor_inline`
/// spliced (its id is in `inlined_ctor_sites`) — the inlined owned
/// containers whose first per-field store is a constructor initialisation.
fn inlined_container_locals(block: &HirBlock, sites: &HashSet<HirNodeId>) -> HashSet<u32> {
    struct Collect<'a> {
        sites: &'a HashSet<HirNodeId>,
        out: HashSet<u32>,
    }
    impl HirVisit for Collect<'_> {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                if let Some(init) = &d.init {
                    if self.sites.contains(&init.id) {
                        self.out.insert(d.local.0);
                    }
                }
            }
            walk_hir_stmt(self, s);
        }
    }
    let mut c = Collect {
        sites,
        out: HashSet::new(),
    };
    c.visit_block(block);
    c.out
}

struct Emitter<'a> {
    plan: &'a FieldPlan,
    ids: &'a mut NodeIdAllocator,
    /// What became of every displaced value this function's walk saw.
    acct: &'a mut Accounting,
    /// Locals bound to an inlined-container allocation (see
    /// [`inlined_container_locals`]).
    inlined_container_locals: HashSet<u32>,
    /// `(local, field_index)` pairs of an inlined container already seen
    /// stored, tracked in program (straight-line) order so the FIRST store —
    /// the spliced constructor init, whose old value is only zero-init null —
    /// is skipped, and every LATER reassignment still reclaims.
    field_initialized: HashSet<(u32, u32)>,
}

impl Emitter<'_> {
    /// The reclaim to splice ahead of a store into `target`, or `None` when
    /// `target` is not a field at all — the one answer that is not a verdict,
    /// because there is no displaced storage to have an opinion about.
    ///
    /// Every other answer goes through [`Accounting::record`], so a field store
    /// this pass looked at and left alone carries the reason it did.
    fn reclaim_for(
        &mut self,
        site: HirNodeId,
        target: &HirLValue,
        value: &HirExpr,
        span: axle_diagnostics::Span,
    ) -> Option<HirStmt> {
        let HirLValue::Field {
            receiver,
            index,
            origin,
        } = target
        else {
            return None;
        };
        let verdict = self.decide(receiver, value, *index, *origin, span);
        let resource = Displaced::of(target, site);
        // A `Held` would mean two producers reached one store. The two emission
        // paths are exclusive, so it cannot happen today; were it to, the
        // second reclaim is dropped rather than emitted, which leaks — the
        // direction this pass runs in everywhere else.
        match (self.acct.record(resource, &verdict), verdict) {
            (Claim::Granted(_), Verdict::Reclaim(stmt)) => Some(*stmt),
            _ => None,
        }
    }

    /// What to do about the value a store into `origin`'s `index` displaces.
    ///
    /// Returns a [`Verdict`], not an `Option`, so a clause added here that
    /// reaches no conclusion does not compile. Each refusal leaks the displaced
    /// value on purpose and says which purpose.
    fn decide(
        &mut self,
        receiver: &HirExpr,
        value: &HirExpr,
        index: u32,
        origin: axle_hir::TypeId,
        span: axle_diagnostics::Span,
    ) -> Verdict {
        if !is_pure_place(receiver) {
            return Verdict::Declined(Decline::ImpureReceiver);
        }
        // The reclaim is spliced *before* the store, so it runs before the
        // value is evaluated. When that value reads the field being reclaimed
        // — `self.buf = new Buf(self.buf.len + 1)`, the ordinary
        // grow-from-the-old-one shape — the read lands in a block this pass
        // just freed. A use-after-free, and one that reads plausible values
        // rather than crashing.
        //
        // Refused rather than reordered: the store's *own* evaluation order is
        // the front end's, and a pass that moved a free past an expression it
        // has not proved side-effect-free would trade this bug for a subtler
        // one. Refusing leaks the displaced value, which is the direction
        // every other clause here runs in.
        if reads_field(value, origin, index) {
            return Verdict::Declined(Decline::ValueReadsField);
        }
        // The constructor-init store of an inlined container's field has no
        // old value to reclaim (the slot is zero-init null). Skip its first
        // store — mirroring the `Constructor`-function skip above for the
        // inlined case — so no `free(null)`-before-init is spliced ahead of
        // it (which the optimiser would treat as a read of an uninitialised
        // field). Later reassignments of the same field still reclaim.
        if let HirExprKind::Local(id) = &receiver.kind {
            if self.inlined_container_locals.contains(&id.0)
                && self.field_initialized.insert((id.0, index))
            {
                return Verdict::Declined(Decline::FirstStore);
            }
        }
        let Some(info) = self.plan.lookup(origin, index) else {
            return Verdict::Declined(Decline::NotEligible);
        };
        let mut recv = receiver.clone();
        axle_hir::refresh_subtree_ids(&mut recv, self.ids);
        let field = OwnedField {
            index,
            ty: info.ty.clone(),
            cleanup: info.cleanup.clone(),
        };
        Verdict::Reclaim(Box::new(field_cleanup_stmt_with_receiver(
            self.ids, recv, origin, span, &field,
        )))
    }
}

impl HirStmtRewrite for Emitter<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
        // A field store in the block's tail position (`fn grow(){ …;
        // self.data = bigger }` — the last expression of a value/void
        // block) is not an `Expression` statement, so it never reaches
        // `rewrite_stmt`. Prepend the reclaim as the block's final
        // statement: it runs immediately before the tail assign evaluates,
        // freeing the old value before the store overwrites it.
        if let Some(result) = block.result.as_deref() {
            if let HirExprKind::Assign(a) = &result.kind {
                if let Some(reclaim) = self.reclaim_for(result.id, &a.target, &a.value, result.span)
                {
                    block.stmts.push(reclaim);
                }
            }
        }
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let Some(reclaim) = self.reclaim_for(e.id, &a.target, &a.value, stmt.span) {
                    out.push(reclaim);
                }
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Whether `expr` reads field `index` of `origin` anywhere inside it.
///
/// Keyed on the `(class, field)` pair rather than on the receiver, so
/// `a.buf = new Buf(b.buf.len)` is refused too. That is over-refusal — `b` may
/// be a different object — and it is the side to be wrong on: the cost is one
/// leaked buffer on a shape nobody writes, against a use-after-free on a shape
/// everybody does.
pub(super) fn reads_field(expr: &HirExpr, origin: axle_hir::TypeId, index: u32) -> bool {
    struct Scan {
        origin: axle_hir::TypeId,
        index: u32,
        found: bool,
    }
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &e.kind {
                if f.origin == self.origin && f.index == self.index {
                    self.found = true;
                }
            }
            visitor::walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan {
        origin,
        index,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

/// `true` when re-reading `expr` has no observable effect — a bare
/// receiver (`self` / a parameter / a local) or a field projection chain of
/// one. Excludes calls, indexing, and derefs (a side effect or an
/// unrepeatable read), so the reclaim never double-evaluates a receiver.
pub(super) fn is_pure_place(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::SelfExpr | HirExprKind::Param(_) | HirExprKind::Local(_) => true,
        HirExprKind::Field(fe) | HirExprKind::SafeField(fe) => is_pure_place(&fe.receiver),
        HirExprKind::Cast(c) => is_pure_place(&c.expr),
        _ => false,
    }
}
