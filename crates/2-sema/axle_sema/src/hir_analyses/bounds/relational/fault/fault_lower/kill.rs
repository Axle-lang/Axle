//! Guard-*invalidation* for conditional-fault elision: which dominating
//! `i < recv.len()` guards a statement's subtree kills.
//!
//! Two channels, both conservative by construction — a missed kill is an
//! out-of-bounds read, an extra one only keeps a checked call:
//! - [`assigned_bindings`]: the index / receiver bindings the subtree writes or
//!   takes the address of;
//! - [`invalidates_all_guards`]: a mutation the binding level cannot see — a call
//!   that may shrink a container, a store through a field or pointer, or a hand-off
//!   to code running concurrently.
//!
//! [`Lower::retain_surviving`] applies both to a guard set; the block walk, the
//! leaf statements and the loop / `try` entries all go through it, so the one
//! definition of "this guard survives that statement" is the one here.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ExprWrite, FunctionId, HirCallExpr, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind,
};

use super::lower::{Binding, LenGuard, Lower};
use super::splice::binding;
use crate::hir_analyses::relational::graph::field_barrier::hands_off_to_another_task;
use crate::hir_analyses::relational::methods::MethodTable;

/// The bindings a statement's whole subtree may write — the target of an
/// assignment / compound-assignment / `++`/`--`, and any binding whose address
/// it takes (`&x` can alias a later mutation). A guard mentioning any of these
/// is dropped for what follows, so a loop-header guard is never trusted past the
/// increment that invalidates it. Conservative by construction: an address-of or
/// an assignment on *any* path drops the guard, never the reverse.
pub(super) fn assigned_bindings(s: &HirStmt) -> HashSet<Binding> {
    let mut written = WrittenBindings::default();
    walk_hir_stmt(&mut written, s);
    written.bindings
}

/// The bindings an expression subtree may write — the header twin of
/// [`assigned_bindings`]. An `if` condition, a `synchronized` lock or a loop
/// header is evaluated *before* the sub-block it dominates, so a header that
/// rebinds the index / receiver a guard names must drop that guard from the
/// sub-block's base, exactly as a writing sibling statement does for the
/// statements that follow it.
pub(super) fn expression_assigned_bindings(e: &HirExpr) -> HashSet<Binding> {
    let mut written = WrittenBindings::default();
    written.visit_expr(e);
    written.bindings
}

/// The scan behind [`assigned_bindings`] and [`expression_assigned_bindings`].
#[derive(Default)]
struct WrittenBindings {
    bindings: HashSet<Binding>,
}

impl HirVisit for WrittenBindings {
    fn visit_expr(&mut self, e: &HirExpr) {
        match e.kind.write() {
            Some(ExprWrite::Place(HirLValue::Local(id))) => {
                self.bindings.insert(Binding::Local(*id));
            }
            Some(ExprWrite::Place(HirLValue::Param(id))) => {
                self.bindings.insert(Binding::Param(*id));
            }
            Some(ExprWrite::AddrOf(inner)) => {
                if let Some(b) = binding(inner) {
                    self.bindings.insert(b);
                }
            }
            // A store through a field, an element or a pointer rebinds no
            // name; the channel that sees it is `invalidates_all_guards`.
            Some(ExprWrite::Place(
                HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error,
            ))
            | None => {}
        }
        walk_hir_expr(self, e);
    }
}

/// `true` when `s`'s subtree may change *some* container's length through a
/// channel the binding-level [`assigned_bindings`] kill cannot see — so **every**
/// length-guard in force must be dropped, not just the ones naming a reassigned
/// binding.
///
/// The channels a snapshot `recv.len()` bound can be silently invalidated by:
/// - a **call to anything but a recognised pure accessor** — a length accessor, or
///   a bounded read whose happy path is itself a read (see
///   [`Lower::retain_surviving`] and `ProgramIndexes::pure`). Any other callee
///   (`list.clear()`, `list.removeAt(j)`, a constructor, an unresolved / native /
///   indirect target) may shrink a container reached through an alias or the heap;
/// - a **`super` constructor call**, which runs a base-class body of unknown
///   effect;
/// - a **store to a struct field or through a pointer** (`self.len = 0`,
///   `*p = 0`) — which may write a length field, possibly through an alias;
/// - a **hand-off to concurrent code** — see [`GuardKillWalk::kills`].
///
/// An element store (`data[i] = v`, a `HirLValue::Index`) is *not* invalidating —
/// it changes contents, never the logical length. `pure` is the set of recognised
/// pure-accessor `FunctionId`s (see `ProgramIndexes::pure`): the only calls that
/// mutate nothing. `table` resolves a `Method` call to its monomorphised
/// `FunctionId`.
pub(super) fn invalidates_all_guards(
    s: &HirStmt,
    pure: &HashSet<FunctionId>,
    table: &MethodTable,
) -> bool {
    let mut walk = GuardKillWalk {
        pure,
        table,
        hit: false,
    };
    walk.visit_stmt(s);
    walk.hit
}

/// `true` when evaluating `e` may change some container's length through a
/// channel the binding-level kill cannot see — the header twin of
/// [`invalidates_all_guards`]. An `if` condition or a `synchronized` lock runs
/// its own effects before the sub-block it guards, so a mutation there drops
/// every length-guard from that sub-block's base exactly as a mutating sibling
/// statement drops it from the statements that follow.
pub(super) fn expression_invalidates_all_guards(
    e: &HirExpr,
    pure: &HashSet<FunctionId>,
    table: &MethodTable,
) -> bool {
    let mut walk = GuardKillWalk {
        pure,
        table,
        hit: false,
    };
    walk.visit_expr(e);
    walk.hit
}

/// The subtree walk behind [`invalidates_all_guards`], stopping at the first
/// kill.
struct GuardKillWalk<'a> {
    pure: &'a HashSet<FunctionId>,
    table: &'a MethodTable,
    hit: bool,
}

impl GuardKillWalk<'_> {
    /// A pure length-accessor / bounded-read call mutates nothing. Any other
    /// resolved callee — or an unresolved / indirect / native one
    /// (`MethodTable::callee` → `None`, e.g. a `Constructor` target) — may shrink
    /// a container.
    fn call_kills(&self, call: &HirCallExpr) -> bool {
        !self
            .table
            .callee(call)
            .is_some_and(|callee| self.pure.contains(&callee))
    }

    /// Whether this one node, not its subtree, invalidates every guard.
    ///
    /// Kill when code of unknown effect runs: a call that may shrink a
    /// container, or a store through a field / pointer that may write a length
    /// (`self.len--`). Kill too when another task may run between the guard and
    /// the access — a launch, a suspension or a scheduler registration — on the
    /// one list [`hands_off_to_another_task`] holds, shared with the
    /// field-barrier scan so the two cannot disagree about which kinds hand off
    /// control. A guard a missed hand-off fails to kill is an out-of-bounds
    /// access; an extra one only keeps a checked call.
    ///
    /// Not a kill: `HandleIsDone` and `HandleIsAlive` are non-driving peeks that
    /// run nothing and suspend nothing. Their operand is a child the walk visits.
    fn kills(&self, kind: &HirExprKind) -> bool {
        match kind {
            HirExprKind::Call(call) => self.call_kills(call),
            // `self.len--` shrinks a length field through a field lvalue.
            HirExprKind::Assign(_) | HirExprKind::Compound(_) | HirExprKind::IncDec(_) => {
                matches!(
                    kind.write(),
                    Some(ExprWrite::Place(
                        HirLValue::Field { .. } | HirLValue::Deref(_)
                    ))
                )
            }
            // Every other kind kills only if it hands control to another task;
            // the classifier above decides that, and is exhaustive.
            other => hands_off_to_another_task(other),
        }
    }
}

impl HirVisit for GuardKillWalk<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if self.hit {
            return;
        }
        if matches!(s.kind, HirStmtKind::SuperCall(_)) {
            self.hit = true;
            return;
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        if self.hit {
            return;
        }
        if self.kills(&e.kind) {
            self.hit = true;
            return;
        }
        walk_hir_expr(self, e);
    }
}

impl Lower<'_> {
    /// Drop from `guards` every guard `s` may invalidate — all of them when `s`
    /// holds a mutation the binding level cannot see, else the ones naming a
    /// binding `s` writes.
    ///
    /// Applied to a statement *after* it ran, this is the sequential kill. Applied
    /// to a whole loop or `try` statement *before* its parts are walked, it is the
    /// back-edge / unwind kill: the body re-enters after a later statement of the
    /// previous iteration, and a handler runs after any prefix of the protected
    /// block, so what the statement as a whole may invalidate cannot be assumed at
    /// any of its entries.
    pub(super) fn retain_surviving(&self, guards: &mut Vec<LenGuard>, s: &HirStmt) {
        if guards.is_empty() {
            return;
        }
        if invalidates_all_guards(s, &self.program.pure, &self.program.table) {
            guards.clear();
            return;
        }
        let killed = assigned_bindings(s);
        if !killed.is_empty() {
            guards.retain(|g| !killed.contains(&g.idx) && !killed.contains(&g.recv));
        }
    }

    /// [`Self::retain_surviving`] for a *header* expression: drop from `guards`
    /// every guard the expression may invalidate before it runs. Applied to an
    /// `if` condition or a `synchronized` lock, whose effects run before the arm
    /// they select — so the arm's base is the guards the header leaves standing,
    /// never the report of an earlier dominating statement.
    pub(super) fn retain_surviving_expr(&self, guards: &mut Vec<LenGuard>, e: &HirExpr) {
        if guards.is_empty() {
            return;
        }
        if expression_invalidates_all_guards(e, &self.program.pure, &self.program.table) {
            guards.clear();
            return;
        }
        let killed = expression_assigned_bindings(e);
        if !killed.is_empty() {
            guards.retain(|g| !killed.contains(&g.idx) && !killed.contains(&g.recv));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAwait, HirAwaitTimeout, HirBlock, HirCoroCreate, HirIncDecExpr, HirJoinCreate,
        HirNodeId, HirSpawn, HirSuperCall, HirType, IncDecOp, LocalId, SpawnRuntime, TypeId,
    };

    use super::*;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn stmt_of(kind: HirExprKind) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expr(kind)), Span::dummy())
    }

    fn lit() -> Box<HirExpr> {
        Box::new(expr(HirExprKind::IntLiteral(1)))
    }

    fn kills_all(s: &HirStmt) -> bool {
        invalidates_all_guards(s, &HashSet::new(), &MethodTable::default())
    }

    fn inc(target: HirLValue) -> HirExprKind {
        HirExprKind::IncDec(HirIncDecExpr {
            target,
            op: IncDecOp::PostInc,
        })
    }

    /// A `super(...)` runs a base-class body of unknown effect, so no length
    /// guard survives it. Reddens when the statement kind is left out of the walk.
    #[test]
    fn test_invalidates_all_guards_super_call_statement_kills() {
        let s = HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![],
                base_ctor: None,
            }),
            Span::dummy(),
        );
        assert!(kills_all(&s));
    }

    /// Another task runs across an `await`, a timed `await` and a started `async`
    /// block, and may shrink any container it reaches.
    #[test]
    fn test_invalidates_all_guards_suspension_and_async_block_kill() {
        let awaited = stmt_of(HirExprKind::Await(HirAwait {
            future: lit(),
            unwind: Default::default(),
        }));
        let timed = stmt_of(HirExprKind::AwaitTimeout(HirAwaitTimeout {
            future: lit(),
            millis: lit(),
            unwind: Default::default(),
        }));
        let block = stmt_of(HirExprKind::AsyncBlock(Box::new(HirBlock::new(
            vec![],
            Span::dummy(),
        ))));
        assert!(kills_all(&awaited));
        assert!(kills_all(&timed));
        assert!(kills_all(&block));
    }

    /// A launched task, a created coroutine and a created join all hand work to
    /// the scheduler, which may run it while the guarded access is pending.
    #[test]
    fn test_invalidates_all_guards_task_launch_and_registration_kill() {
        let spawned = stmt_of(HirExprKind::Spawn(HirSpawn::launch(
            lit(),
            SpawnRuntime::Task,
        )));
        let coroutine = stmt_of(HirExprKind::CoroCreate(HirCoroCreate {
            resume: FunctionId::new(0),
            frame_type: TypeId::new(1),
            args: vec![],
        }));
        let join = stmt_of(HirExprKind::JoinCreate(HirJoinCreate::new(
            lit(),
            HirType::I64,
        )));
        assert!(kills_all(&spawned));
        assert!(kills_all(&coroutine));
        assert!(kills_all(&join));
    }

    /// A readiness / liveness peek runs and suspends nothing, so it keeps the
    /// guards; its operand is still walked, so a killing operand kills.
    #[test]
    fn test_invalidates_all_guards_handle_peek_keeps_guards_but_walks_operand() {
        let done = stmt_of(HirExprKind::HandleIsDone(lit()));
        let alive = stmt_of(HirExprKind::HandleIsAlive(lit()));
        assert!(!kills_all(&done));
        assert!(!kills_all(&alive));
        let awaited_operand = Box::new(expr(HirExprKind::Await(HirAwait {
            future: lit(),
            unwind: Default::default(),
        })));
        assert!(kills_all(&stmt_of(HirExprKind::HandleIsDone(
            awaited_operand
        ))));
    }

    /// A local counter changes a binding, never a length, so it must not drop
    /// unrelated guards; a store through a field may write a length and must.
    #[test]
    fn test_invalidates_all_guards_field_step_kills_and_local_step_does_not() {
        let field = HirLValue::Field {
            receiver: Box::new(expr(HirExprKind::SelfExpr)),
            index: 0,
            origin: TypeId::new(1),
            bytes: Default::default(),
        };
        assert!(kills_all(&stmt_of(inc(field))));
        let local = stmt_of(inc(HirLValue::Local(LocalId::new(3))));
        assert!(!kills_all(&local));
        assert!(assigned_bindings(&local).contains(&Binding::Local(LocalId::new(3))));
    }

    /// Taking an address hands out a write the walk cannot follow, so the operand
    /// binding is treated as written.
    #[test]
    fn test_assigned_bindings_address_of_counts_as_a_write() {
        let s = stmt_of(HirExprKind::AddrOf(Box::new(expr(HirExprKind::Local(
            LocalId::new(5),
        )))));
        assert!(assigned_bindings(&s).contains(&Binding::Local(LocalId::new(5))));
        let read = stmt_of(HirExprKind::Local(LocalId::new(5)));
        assert!(assigned_bindings(&read).is_empty());
    }
}
