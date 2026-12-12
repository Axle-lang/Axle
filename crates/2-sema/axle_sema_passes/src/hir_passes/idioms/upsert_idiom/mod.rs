//! Upsert-idiom fusion: spend one container probe where the source spends two.
//!
//! The counting idiom (`c = m.getOrDefault(w, 0); m.put(w, c + 1)`) hashes, probes
//! and compares the key twice. A container that declares the five `@upsert` roles
//! ([`axle_hir_core::verdict::UpsertRole`]) lets the probe be spent once and its index carried
//! across the read and the write. No method name appears here: the roles name the
//! parts, so any container that declares them fuses, and one that does not is left
//! alone.
//!
//! # Why carrying the index is sound
//!
//! The carried index stays valid only where [`slot_preserving`] proves the two
//! methods move no geometry — no rehash, no grow between the read and the write,
//! either of which would invalidate the slot the index names — and [`inert`] proves
//! the update calls nothing that could observe or mutate the table. The probe and
//! the insert themselves are exempt: they are the two operations whose effect the
//! fusion is defined to reproduce. Both proofs run whole-program and are one-sided,
//! so an unresolved callee denies the fusion rather than granting it.
//!
//! # The shape of the rewrite
//!
//! [`recognise`] matches the read/modify/write statement pair ([`shape`]), resolves
//! each part through the container's `@upsert` roles ([`roles`]), and emits an `if`
//! over the probe's present/absent outcome — one arm updating the found slot, the
//! other inserting — carrying three `let`s and four method calls. That output is
//! ordinary HIR codegen already handles.
//!
//! The walk ([`Fuser`]) offers every block to [`Fuser::fuse_block`] before
//! descending, so a pair inside a loop body is reached like any other.
//!
//! Entry: before `string_acquire`, so that pass puts the surviving-key clone on
//! the insert arm alone. Exit: every recognised pair in every function body is
//! rewritten in place, fresh locals and node ids minted through [`LocalMinter`] and
//! `NodeIdAllocator` so no id the surrounding body holds is renumbered. A program
//! where no function declares an `upsert_role` returns before the whole-program
//! walk, and a container that declared the roles but cannot prove the window is
//! absent from [`roles::resolve`], exactly like one that declared nothing.
//! Submodules: [`inert`], [`recognise`], [`roles`], [`shape`], [`slot_preserving`].

mod inert;
mod recognise;
mod roles;
mod shape;
mod slot_preserving;
#[cfg(test)]
mod tests;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, MethodId, TypeId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirCallTarget, HirCmpBinary, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use crate::hir_passes::LocalMinter;
use recognise::Upsert;
use roles::UpsertOps;

/// The pass's name in the pre-check table and in the decision journal: its
/// verdicts and the driver's effect row are filed under one label.
pub(crate) const PASS_NAME: &str = "upsert_idiom";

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
    let preserving = slot_preserving::compute(program);
    let ops = roles::resolve(program, &preserving);
    if ops.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    for f in program.functions.iter_mut() {
        let mut minter = LocalMinter::for_function(f);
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
    minter: &'a mut LocalMinter,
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
        let mut out = src.clone();
        refresh_subtree_ids(&mut out, self.ids);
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
                mutability: Mutability::Mutable,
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
