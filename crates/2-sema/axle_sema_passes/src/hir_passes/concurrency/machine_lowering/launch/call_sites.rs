//! Every call to a lowered machine becomes a [`HirExprKind::CoroCreate`] of
//! its frame — in a body, in a freshly built machine, and in the unwind-cleanup
//! lists a raising node replays.
//!
//! Entry: the frame of each lowered function, by `FunctionId`. Exit: no plain
//! `Call` to a machine remains anywhere in the program.

use std::collections::HashMap;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};

use axle_hir::expr::{HirCallTarget, HirCoroCreate, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::cfg::unwind;

/// The frame minted for each machine lowered by [`run`].
#[derive(Default)]
pub(in super::super) struct MachineFrames {
    pub(in super::super) by_function: HashMap<FunctionId, TypeId>,
}

impl MachineFrames {
    /// The `(class, slot)` index of every frame.
    ///
    /// A method call names its callee positionally — the slot is an index into
    /// the type's `methods` table, as [`HirProgram::resolve_method`] reads it —
    /// not by `FunctionId`. Without this second index a `Klass::work()` call
    /// keeps a plain `Call` to what is now `i64 work(frame*)`, and codegen
    /// hands it the user arguments: IR that fails LLVM verification. Built
    /// once, before the rewrite takes `&mut` on the functions, so the walker
    /// never borrows the program again.
    pub(in super::super) fn by_method_slot(
        &self,
        program: &HirProgram,
    ) -> HashMap<(TypeId, MethodId), (FunctionId, TypeId)> {
        program
            .method_functions()
            .filter_map(|(slot, fid)| {
                let frame = self.by_function.get(&fid)?;
                Some((slot, (fid, *frame)))
            })
            .collect()
    }
}

/// Call-site rewriter: a call to a machine — named by id (a free
/// function) or by class slot (a method, static or not) — becomes a
/// [`HirExprKind::CoroCreate`] of its frame, in a body or in the unwind-cleanup
/// list a raising node carries.
///
/// The expression's type is already `Future<T>` (stamped at call typing), and
/// the arguments travel verbatim: an instance method's receiver is `args[0]` on
/// both sides, because the frame's first field is the `self` parameter it
/// promoted.
pub(in super::super) struct CallSites<'a> {
    pub(in super::super) frames: &'a HashMap<FunctionId, TypeId>,
    pub(in super::super) method_frames: &'a HashMap<(TypeId, MethodId), (FunctionId, TypeId)>,
}

impl HirVisitMut for CallSites<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        let span = stmt.span;
        if let Some(cleanups) = stmt.unwind_cleanups_mut_keeping_set() {
            self.rewrite_stmts(cleanups, span);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        self.rewrite_unwind_cleanups(expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let (resume, frame_type) = match call.target {
            HirCallTarget::Function(fid) => match self.frames.get(&fid) {
                Some(&frame) => (fid, frame),
                None => return,
            },
            HirCallTarget::Method { class, method } => {
                match self.method_frames.get(&(class, method)) {
                    Some(&pair) => pair,
                    None => return,
                }
            }
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::Constructor(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return,
        };
        let args = mem::take(&mut call.args);
        let lent_arguments = call.effect.lent_arguments();
        expr.kind = HirExprKind::CoroCreate(HirCoroCreate {
            resume,
            frame_type,
            args,
            lent_arguments,
        });
    }
}

impl CallSites<'_> {
    pub(in super::super) fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }

    /// Rewrite the statements a raising node replays on its unwind edge.
    ///
    /// The canonical walker does not descend a node-carried cleanup list, so a
    /// `defer work();` over a machine `work` would leave a plain call to
    /// `i64 resume(frame*)`. Both lists a call carries are rewritten.
    fn rewrite_unwind_cleanups(&mut self, expr: &mut HirExpr) {
        let span = expr.span;
        if let HirExprKind::Call(call) = &mut expr.kind {
            let Some(site) = call.effect.site.as_mut() else {
                return;
            };
            let cleanups = &mut site.unwind_cleanups;
            if cleanups.stmts.is_empty() && cleanups.withheld.is_empty() {
                return;
            }
            self.rewrite_stmts(&mut cleanups.stmts, span);
            for level in &mut cleanups.withheld {
                self.rewrite_stmts(&mut level.stmts, span);
            }
            return;
        }
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            self.rewrite_stmts(cleanups, span);
        }
    }

    fn rewrite_stmts(&mut self, stmts: &mut Vec<HirStmt>, span: Span) {
        let mut block = HirBlock::new(mem::take(stmts), span);
        self.rewrite_block(&mut block);
        *stmts = block.stmts;
    }
}
