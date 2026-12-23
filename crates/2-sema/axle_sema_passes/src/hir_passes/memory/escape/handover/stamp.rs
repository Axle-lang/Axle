//! The mutable walk that writes every launch's handover.
//!
//! Entry: a function body with no handover written. Exit: every `Spawn` node
//! carries one handover per argument, through [`HirSpawn::set_handover`], and a
//! thread launch the walk its discarded result is owed
//! ([`HirSpawn::set_result_release`]).
//!
//! Two layers, because the two answers are asked of different things. Every
//! launch, wherever it sits, gets its baseline from its arguments alone
//! ([`super::fate`]). A launch that is a whole statement is then asked, of the
//! block holding it, which named arguments it is the last use of
//! ([`super::last_use`]) — a question the expression walk cannot answer,
//! because it is about the statements around the launch. The block question is
//! answered first, read-only, and applied after the statement's own walk so
//! the baseline never overwrites it.

use std::collections::{HashMap, HashSet};

use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::expr::{ArgHandover, HirExpr, HirExprKind, HirSpawn};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use super::binding::BlockScope;
use super::last_use::{handed_at, top_launch_mut, FunctionFacts, Handed, RootedArgument};

/// Stamp every launch in `block`, nested blocks included. `scope` says whether
/// `block` may run more than once per call.
pub(super) fn stamp_block(block: &mut HirBlock, scope: BlockScope, cx: &FunctionFacts<'_>) {
    let handed: Vec<Handed> = (0..block.stmts.len())
        .map(|k| handed_at(block, k, scope, cx))
        .collect();
    for (stmt, handed) in block.stmts.iter_mut().zip(handed) {
        let mut baseline = Baseline {
            cx,
            scope: scope.within(stmt),
        };
        walk_hir_stmt_mut(&mut baseline, stmt);
        if handed.is_empty() {
            continue;
        }
        if let Some(spawn) = top_launch_mut(stmt) {
            hand_over(spawn, &handed, cx);
        }
    }
    if let Some(tail) = block.result.as_deref_mut() {
        Baseline { cx, scope }.visit_expr(tail);
    }
}

/// Upgrade the named arguments in `handed` to transferred, with the release
/// their local's type is owed, and the arguments reading a field of an object
/// the task takes to the root transfer carrying that object's release.
fn hand_over(spawn: &mut HirSpawn, handed: &Handed, cx: &FunctionFacts<'_>) {
    let named: HashSet<usize> = handed.named.iter().copied().collect();
    let rooted: HashMap<usize, &RootedArgument> =
        handed.rooted.iter().map(|arg| (arg.index, arg)).collect();
    let handover: Vec<ArgHandover> = spawn
        .launch_args()
        .iter()
        .enumerate()
        .map(|(index, arg)| {
            if let Some(rooted) = rooted.get(&index) {
                return ArgHandover::RootTransferred {
                    root: rooted.root,
                    release: rooted.release.clone(),
                };
            }
            let release = if named.contains(&index) {
                cx.tables.release_of(&arg.ty)
            } else {
                None
            };
            match release {
                Some(release) => ArgHandover::Transferred(release),
                None => spawn.arg_handover(index).clone(),
            }
        })
        .collect();
    spawn.set_handover(handover);
}

/// The baseline every launch gets, and the descent into nested blocks, each of
/// which answers its own block question.
struct Baseline<'a, 'b> {
    cx: &'a FunctionFacts<'b>,
    /// Whether the blocks under the statement being walked may run again.
    scope: BlockScope,
}

impl HirVisitMut for Baseline<'_, '_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        stamp_block(block, self.scope, self.cx);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::Spawn(spawn) = &mut expr.kind {
            let handover = spawn
                .launch_args()
                .iter()
                .enumerate()
                .map(|(index, arg)| {
                    self.cx
                        .tables
                        .baseline(&spawn.call, index, arg, &self.cx.local_tys)
                })
                .collect();
            spawn.set_handover(handover);
            let walked = match spawn.runtime {
                SpawnRuntime::Task | SpawnRuntime::Coroutine => None,
                SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => {
                    self.cx.tables.thread_result_walk(&spawn.call)
                }
            };
            spawn.set_result_release(walked);
        }
    }
}
