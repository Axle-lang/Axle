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

use super::eligibility::FieldPlan;
use crate::hir_builder::synth_dtor::field_cleanup::{field_cleanup_stmt_with_receiver, OwnedField};
use axle_hir::visitor::{
    walk_block_rewrite, walk_hir_stmt, walk_stmt_rewrite, HirStmtRewrite, HirVisit,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, NodeIdAllocator,
};
use std::collections::HashSet;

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
        // Constructors are skipped so the reclaim never depends on the
        // field being null before its first store: outside a ctor the field
        // is already set (by the ctor, or zero-init'd null), so the old value
        // is always valid; a ctor's own first store has no old value to
        // reclaim, and were `zero_init`'s memset ever elided the field would
        // hold garbage there — the one case skipping ctors rules out.
        if f.is_native
            || matches!(
                f.kind,
                HirFunctionKind::Destructor { .. } | HirFunctionKind::Constructor { .. }
            )
        {
            continue;
        }
        let mut emitter = Emitter {
            plan,
            ids: &mut ids,
            inlined_container_locals: inlined_container_locals(&f.body, &inlined_sites),
            field_initialized: HashSet::new(),
        };
        emitter.rewrite_block(&mut f.body);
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
    /// The reclaim statement for a store into `target`, or `None` when the
    /// target is not an eligible field, its receiver is not a pure place, or
    /// the value being stored still reads the field.
    fn reclaim_for(
        &mut self,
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
        if !is_pure_place(receiver) {
            return None;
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
        if reads_field(value, *origin, *index) {
            return None;
        }
        // The constructor-init store of an inlined container's field has no
        // old value to reclaim (the slot is zero-init null). Skip its first
        // store — mirroring the `Constructor`-function skip above for the
        // inlined case — so no `free(null)`-before-init is spliced ahead of
        // it (which the optimiser would treat as a read of an uninitialised
        // field). Later reassignments of the same field still reclaim.
        if let HirExprKind::Local(id) = &receiver.kind {
            if self.inlined_container_locals.contains(&id.0)
                && self.field_initialized.insert((id.0, *index))
            {
                return None;
            }
        }
        let info = self.plan.lookup(*origin, *index)?;
        let mut recv = (**receiver).clone();
        axle_hir::refresh_subtree_ids(&mut recv, self.ids);
        let field = OwnedField {
            index: *index,
            ty: info.ty.clone(),
            cleanup: info.cleanup.clone(),
        };
        Some(field_cleanup_stmt_with_receiver(
            self.ids, recv, *origin, span, &field,
        ))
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
                if let Some(reclaim) = self.reclaim_for(&a.target, &a.value, result.span) {
                    block.stmts.push(reclaim);
                }
            }
        }
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let Some(reclaim) = self.reclaim_for(&a.target, &a.value, stmt.span) {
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
fn reads_field(expr: &HirExpr, origin: axle_hir::TypeId, index: u32) -> bool {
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
            axle_hir::visitor::walk_hir_expr(self, e);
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
fn is_pure_place(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::SelfExpr | HirExprKind::Param(_) | HirExprKind::Local(_) => true,
        HirExprKind::Field(fe) | HirExprKind::SafeField(fe) => is_pure_place(&fe.receiver),
        HirExprKind::Cast(c) => is_pure_place(&c.expr),
        _ => false,
    }
}
