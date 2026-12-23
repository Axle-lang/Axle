//! Every call to a lowered `async fn` becomes a [`HirExprKind::CoroCreate`] of
//! its frame — in a body, in a freshly built machine, and in the unwind-cleanup
//! lists a raising node replays.
//!
//! Entry: the frame of each lowered function, by `FunctionId`. Exit: no plain
//! `Call` to an async fn remains anywhere in the program.

use std::collections::HashMap;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};

use axle_hir::expr::{HirCallTarget, HirCoroCreate, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::cfg::unwind;

/// The frame minted for each async function lowered by [`run`].
#[derive(Default)]
pub(super) struct AsyncFrames {
    pub(super) by_function: HashMap<FunctionId, TypeId>,
}

impl AsyncFrames {
    /// The `(class, slot)` index of every frame.
    ///
    /// A method call names its callee positionally — the slot is an index into
    /// the type's `methods` table, as [`HirProgram::resolve_method`] reads it —
    /// not by `FunctionId`. Without this second index a `Klass::work()` call
    /// keeps a plain `Call` to what is now `i64 work(frame*)`, and codegen
    /// hands it the user arguments: IR that fails LLVM verification. Built
    /// once, before the rewrite takes `&mut` on the functions, so the walker
    /// never borrows the program again.
    pub(super) fn by_method_slot(
        &self,
        program: &HirProgram,
    ) -> HashMap<(TypeId, MethodId), (FunctionId, TypeId)> {
        let mut out = HashMap::new();
        for (tid, def) in program.types.iter() {
            // The same arms `HirProgram::resolve_method` reads: a trait or an
            // alias holds no method table a call site can index.
            let methods = match def {
                HirTypeDef::Class { methods, .. }
                | HirTypeDef::Exception { methods, .. }
                | HirTypeDef::Struct { methods, .. }
                | HirTypeDef::Enum { methods, .. } => methods,
                HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => continue,
            };
            for (slot, &fid) in methods.iter().enumerate() {
                if let Some(&frame) = self.by_function.get(&fid) {
                    out.insert((*tid, MethodId::new(slot as u32)), (fid, frame));
                }
            }
        }
        out
    }
}

/// Call-site rewriter: a call to an async fn — named by id (a free
/// function) or by class slot (a method, static or not) — becomes a
/// [`HirExprKind::CoroCreate`] of its frame, in a body or in the unwind-cleanup
/// list a raising node carries.
///
/// The expression's type is already `Future<T>` (stamped at call typing), and
/// the arguments travel verbatim: an instance method's receiver is `args[0]` on
/// both sides, because the frame's first field is the `self` parameter it
/// promoted.
pub(super) struct CallSites<'a> {
    pub(super) frames: &'a HashMap<FunctionId, TypeId>,
    pub(super) method_frames: &'a HashMap<(TypeId, MethodId), (FunctionId, TypeId)>,
}

impl HirVisitMut for CallSites<'_> {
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
    pub(super) fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_hir_block_mut(self, block);
    }

    /// Rewrite the statements a raising node replays on its unwind edge.
    ///
    /// The canonical walker does not descend a node-carried cleanup list, so a
    /// `defer work();` over an async `work` would leave a plain call to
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
