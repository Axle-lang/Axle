//! Spending one probe where the source spends two.
//!
//! # Why it exists
//!
//! ```text
//! let c = counts.getOrDefault(w, 0);
//! counts.put(w, c + 1);
//! ```
//!
//! is the counting idiom, and it hashes the key twice, walks the probe chain
//! twice, and compares the key twice. Measured on `word_freq_topk` (three
//! million updates over two hundred thousand distinct keys), the second probe
//! alone is **166 ms of 425** — and no allocator work touches it. The key copy
//! `put` takes on a key that is already present is another 32 ms, and it goes
//! the same way here, without this pass mentioning copies at all.
//!
//! # What it rewrites to
//!
//! A container declares which of its methods play the five parts, with
//! `@upsert("…")` ([`axle_hir::UpsertRole`]). Three of them address a slot
//! directly, so the probe is spent once:
//!
//! ```text
//! let __slot = counts.<probe>(w);              // the only probe
//! let c      = counts.<slot_read>(__slot, 0);  // no probe
//! let __upd  = c + 1;                          // evaluated once
//! if (__slot >= 0) { counts.<slot_write>(__slot, __upd); }
//! else             { counts.<insert>(w, __upd); }
//! ```
//!
//! **No method name appears anywhere in this pass.** The stdlib's `HashMap`
//! earns the fusion because it declared the roles, and so does any other
//! container that declares them — renaming `getOrDefault` changes nothing here,
//! and deleting its annotation costs a probe and nothing else.
//!
//! `c` keeps its original `LocalId`, so every later read of it goes on working
//! without this pass having to find them.
//!
//! **The slot stays valid across the read and the write because that is
//! proven**, not because the role says so. A declaration names which method
//! plays a part; it carries no authority over whether the method rehashes, and a
//! `slot_write` that did would write through a stale index into a freed buffer.
//! [`hir_analyses::slot_preserving`](crate::hir_analyses::slot_preserving)
//! answers that question from the two bodies — no whole-field store, no
//! allocation, no teardown, and nothing called that fails the same test — and a
//! container whose two methods do not pass is left alone. The probe and the
//! insert are exempt: the first hands the index out, the second runs on the arm
//! that has none.
//!
//! # Where the key copy goes
//!
//! It is not mentioned here, and that is the point of running **before**
//! `container_acquire`. That pass clones a surviving `string` argument at every
//! call site whose parameter is stamped `Consumes`; it runs next, sees the
//! insert this pass left in the `else` arm, and puts the clone there — on the
//! insert path only. Running after it instead would mean finding the clone,
//! moving it into a branch, and keeping its release in step: three chances to
//! be wrong in exchange for nothing.
//!
//! # Sema decides, codegen transcribes
//!
//! The output is an `if`, three `let`s and four method calls — ordinary HIR
//! every existing lowerer already handles. Codegen learns nothing about maps.

mod inert;
mod recognise;
mod roles;
mod shape;
#[cfg(test)]
mod tests;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    CmpOp, HirBlock, HirCallTarget, HirCmpBinary, HirElse, HirExpr, HirExprKind, HirIfStmt,
    HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, MethodId, NodeBuilder,
    NodeIdAllocator, ScalarSignedness, TypeId,
};
use recognise::Upsert;
use roles::UpsertOps;

/// Fuse every recognised lookup-then-update pair, in every function body.
pub(crate) fn run(program: &mut HirProgram) {
    // No method declared a role, so nothing can be resolved and the proof has
    // nothing to answer about. Asked first, because the proof is a whole-program
    // walk and a program that never mentions the mechanism should not pay for it.
    if program.functions.iter().all(|f| f.upsert_role.is_none()) {
        return;
    }
    // Resolved before anything is taken apart: a container that declared the five
    // roles but cannot prove the two inside the window is absent from the answer,
    // exactly like one that declared nothing.
    let preserving = crate::hir_analyses::slot_preserving::compute(program);
    let ops = roles::resolve(program, &preserving);
    if ops.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    for f in program.functions.iter_mut() {
        let mut minter = super::LocalMinter::for_function(f);
        let mut fuser = Fuser {
            ops: &ops,
            ids: &mut ids,
            minter: &mut minter,
        };
        fuser.visit_block(&mut f.body);
        minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

/// The walk. Every block is offered to [`Self::fuse_block`] before its children
/// are descended, so a pair inside a loop body is reached like any other.
struct Fuser<'a> {
    ops: &'a UpsertOps,
    ids: &'a mut NodeIdAllocator,
    minter: &'a mut super::LocalMinter,
}

impl NodeBuilder for Fuser<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Fuser<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        self.fuse_block(block);
        walk_hir_block_mut(self, block);
    }
}

/// The spans the fused statements carry: those of the two statements they
/// replace, so a later diagnostic still points at the source that was written.
struct PairSpans {
    lookup: Span,
    update: Span,
}

impl Fuser<'_> {
    /// Replace each recognised pair in `block` with its fused form.
    ///
    /// Left to right, and a rewritten pair is not re-examined: the statements it
    /// produces are not themselves a lookup-then-update, and scanning them again
    /// would only be a way to loop.
    ///
    /// The statements the pair straddles are re-emitted **between the value
    /// binding and the branch**, which is where they were: the value they may
    /// read is bound before them, and the update they precede comes after. They
    /// are inert by [`inert::between`], so nothing about them depends on which
    /// side of the probe they end up on.
    fn fuse_block(&mut self, block: &mut HirBlock) {
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        let mut i = 0;
        while i < block.stmts.len() {
            match recognise::at(self.ops, &block.stmts, i) {
                Some(found) => {
                    let update_at = found.update_at;
                    let spans = PairSpans {
                        lookup: block.stmts[i].span,
                        update: block.stmts[update_at].span,
                    };
                    let (head, tail) = self.fuse(&found, &spans);
                    out.extend(head);
                    out.extend(block.stmts[i + 1..update_at].iter().cloned());
                    out.extend(tail);
                    i = update_at + 1;
                }
                None => {
                    out.push(block.stmts[i].clone());
                    i += 1;
                }
            }
        }
        block.stmts = out;
    }

    /// Build the four statements the pair becomes, split where the statements
    /// it straddles belong: the probe and the value binding go before them, the
    /// updated value and the branch after.
    fn fuse(&mut self, up: &Upsert<'_>, spans: &PairSpans) -> (Vec<HirStmt>, Vec<HirStmt>) {
        let value_ty = up.value_ty.clone();
        let slot = self
            .minter
            .fresh(|id| format!("__slot{}", id.0), HirType::I64, spans.lookup);
        let updated = self.minter.fresh(
            |id| format!("__upd{}", id.0),
            value_ty.clone(),
            spans.update,
        );

        // The probe — the one this pair now spends, where it spent two.
        let locate = {
            let args = vec![self.copy(up.receiver), self.copy(up.key)];
            self.method_call(up.class, up.ops.locate, HirType::I64, args, spans.lookup)
        };
        let slot_decl = self.let_stmt(slot, "__slot", HirType::I64, locate, spans.lookup);

        // The slot read. `c` keeps its own id, so every later read of it is
        // already correct without this pass finding it.
        let read = {
            let slot_read = self.local(slot, HirType::I64, spans.lookup);
            let args = vec![self.copy(up.receiver), slot_read, self.copy(up.default)];
            self.method_call(
                up.class,
                up.ops.value_at,
                value_ty.clone(),
                args,
                spans.lookup,
            )
        };
        let bound_decl = self.let_stmt(
            up.bound,
            up.bound_name,
            value_ty.clone(),
            read,
            spans.lookup,
        );

        // let __upd = <what the update was handed>;   — one evaluation, two arms.
        let updated_init = self.copy(up.updated);
        let value_decl = self.let_stmt(
            updated,
            "__upd",
            value_ty.clone(),
            updated_init,
            spans.update,
        );

        // The hit/miss branch: write the slot already in hand, or insert.
        let hit = {
            let slot_read = self.local(slot, HirType::I64, spans.update);
            let value_read = self.local(updated, value_ty.clone(), spans.update);
            let args = vec![self.copy(up.receiver), slot_read, value_read];
            self.method_call(
                up.class,
                up.ops.set_value_at,
                HirType::Unit,
                args,
                spans.update,
            )
        };
        let miss = {
            let value_read = self.local(updated, value_ty, spans.update);
            let args = vec![self.copy(up.receiver), self.copy(up.key), value_read];
            self.method_call(up.class, up.ops.update, HirType::Unit, args, spans.update)
        };
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: self.slot_found(slot, spans.update),
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Expression(hit), spans.update)],
                    spans.update,
                ),
                else_arm: Some(HirElse::Block(HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Expression(miss), spans.update)],
                    spans.update,
                ))),
            }),
            spans.update,
        );
        (vec![slot_decl, bound_decl], vec![value_decl, branch])
    }

    /// `<slot> >= 0` — the one test both arms turn on. `__locate` answers `-1`
    /// on a miss, so the sign of its answer *is* the hit/miss decision.
    fn slot_found(&mut self, slot: LocalId, span: Span) -> HirExpr {
        let lhs = self.local(slot, HirType::I64, span);
        let rhs = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(0));
        self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::GreaterEq,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    /// A copy of a source subtree, with every node id replaced by a fresh one.
    ///
    /// Node ids are unique program-wide, and the rewrite emits the receiver four
    /// times and the key twice. A bare `clone()` would hand those copies the
    /// same ids as the original — the duplicate the `hir_well_formed` oracle
    /// (I-SEMA-5) rejects, and the aliasing that makes any later node-keyed
    /// table answer for the wrong node.
    fn copy(&mut self, src: &HirExpr) -> HirExpr {
        struct Renumber<'a>(&'a mut NodeIdAllocator);
        impl HirVisitMut for Renumber<'_> {
            fn visit_expr(&mut self, e: &mut HirExpr) {
                e.id = self.0.fresh();
                walk_hir_expr_mut(self, e);
            }
        }
        let mut out = src.clone();
        Renumber(self.ids).visit_expr(&mut out);
        out
    }

    /// A read of `local`.
    fn local(&mut self, local: LocalId, ty: HirType, span: Span) -> HirExpr {
        self.build_expr(span, ty, HirExprKind::Local(local))
    }

    /// `let <local> : <ty> = <init>;`
    fn let_stmt(
        &mut self,
        local: LocalId,
        name: &str,
        ty: HirType,
        init: HirExpr,
        span: Span,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: name.to_string(),
                ty,
                init: Some(init),
                mutability: axle_common::Mutability::Mutable,
            }),
            span,
        )
    }

    /// `<recv>.<method>(<args…>)`, with the receiver already first in `args`.
    fn method_call(
        &mut self,
        class: TypeId,
        method: MethodId,
        ty: HirType,
        args: Vec<HirExpr>,
        span: Span,
    ) -> HirExpr {
        self.build_call(
            span,
            ty,
            HirCallTarget::Method { class, method },
            args,
            span,
        )
    }
}
