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
/// is dropped for what follows, so a loop-header guard is never trusted past
/// the increment that invalidates it.
///
/// Conservative by construction: an address-of or an assignment on *any* path
/// drops the guard, never the reverse.
pub(super) fn assigned_bindings(s: &HirStmt) -> HashSet<Binding> {
    let mut written = WrittenBindings::default();
    walk_hir_stmt(&mut written, s);
    written.bindings
}

/// The bindings an expression subtree may write — the header twin of
/// [`assigned_bindings`].
///
/// An `if` condition, a `synchronized` lock or a loop header is evaluated
/// *before* the sub-block it dominates, so a header that rebinds the index /
/// receiver a guard names must drop that guard from the sub-block's base,
/// exactly as a writing sibling statement does for the statements that follow
/// it.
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
/// An element store (`data[i] = v`, a [`HirLValue::Index`]) is *not*
/// invalidating — it changes contents, never the logical length. `pure` is the
/// set of recognised pure-accessor `FunctionId`s (see `ProgramIndexes::pure`):
/// the only calls that mutate nothing. `table` resolves a `Method` call to its
/// monomorphised [`FunctionId`].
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
/// [`invalidates_all_guards`].
///
/// An `if` condition or a `synchronized` lock runs its own effects before the
/// sub-block it guards, so a mutation there drops every length-guard from that
/// sub-block's base exactly as a mutating sibling statement drops it from the
/// statements that follow.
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
    /// ([`MethodTable::callee`] → `None`, e.g. a `Constructor` target) — may
    /// shrink a container.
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
    /// (`self.len--`).
    ///
    /// Kill too when another task may run between the guard and the access — a
    /// launch, a suspension or a scheduler registration — on the one list
    /// [`hands_off_to_another_task`] holds, shared with the field-barrier scan
    /// so the two cannot disagree about which kinds hand off control. A guard a
    /// missed hand-off fails to kill is an out-of-bounds access; an extra one
    /// only keeps a checked call.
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
    /// Applied to a statement *after* it ran, this is the sequential kill.
    ///
    /// Applied to a whole loop or `try` statement *before* its parts are
    /// walked, it is the back-edge / unwind kill: the body re-enters after a
    /// later statement of the previous iteration, and a handler runs after any
    /// prefix of the protected block, so what the statement as a whole may
    /// invalidate cannot be assumed at any of its entries.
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
    /// every guard the expression may invalidate before it runs.
    ///
    /// Applied to an `if` condition or a `synchronized` lock, whose effects run
    /// before the arm they select — so the arm's base is the guards the header
    /// leaves standing, never the report of an earlier dominating statement.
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
    use std::collections::HashMap;

    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, BoundsCheckPolicy, HirAssignExpr, HirAwait, HirAwaitTimeout, HirBlock,
        HirCallTarget, HirCoroCreate, HirIncDecExpr, HirJoinCreate, HirLenSource, HirNodeId,
        HirSpawn, HirSuperCall, HirType, IncDecOp, IndexSignedness, LocalId, NodeIdAllocator,
        ParamId, SpawnRuntime, TypeId,
    };
    use axle_sema_kernel::relational::Dbc;

    use super::*;
    use crate::hir_analyses::bounds::relational::fault::fault_lower::lower::ProgramIndexes;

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

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn stmt_of_expr(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn assign(target: HirLValue, value: HirExpr) -> HirExprKind {
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        })
    }

    /// `self.<index 0>`: the store a length field is rebound through.
    fn self_field_target() -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(expr(HirExprKind::SelfExpr)),
            index: 0,
            origin: TypeId::new(1),
            bytes: Default::default(),
        }
    }

    /// `local2[local1]`, an element store: it rewrites contents, never a length.
    fn element_target() -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(local(2)),
            idx: Box::new(local(1)),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Checked,
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }
    }

    /// A call whose target the walk cannot resolve, so it may shrink a container.
    fn unresolved_call() -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Indirect(lit()),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    fn direct_call(callee: FunctionId) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(callee),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    /// A `Lower` over no accessors, with `pure` as the recognised pure set, handed
    /// to `check` — the retain methods read nothing else from it.
    fn with_lower<R>(pure: HashSet<FunctionId>, check: impl FnOnce(&Lower<'_>) -> R) -> R {
        let indexes = ProgramIndexes {
            reads: HashMap::new(),
            writes: HashMap::new(),
            lengths: HashMap::new(),
            table: MethodTable::default(),
            pure,
            dataflow_discharged: HashSet::new(),
        };
        let nonneg = HashSet::new();
        let entry = Dbc::new();
        let mut ids = NodeIdAllocator::new(1000);
        let lower = Lower {
            program: &indexes,
            nonneg: &nonneg,
            entry: &entry,
            recv_meta: &[],
            ids: &mut ids,
        };
        check(&lower)
    }

    /// The dominating fact `idx < recv.size()`, with both sides as locals.
    fn len_guard(idx: u32, recv: u32) -> LenGuard {
        LenGuard {
            idx: Binding::Local(LocalId::new(idx)),
            recv: Binding::Local(LocalId::new(recv)),
            class: TypeId::new(1),
            field: 1,
            len_bits: 64,
        }
    }

    /// A store through a `Deref` is an opaque write that may rewrite a length, so
    /// it kills every guard. Reddens when the `Deref` lvalue leaves the kill list.
    #[test]
    fn test_invalidates_all_guards_deref_store_kills() {
        let target = HirLValue::Deref(lit());
        let s = stmt_of(assign(target, expr(HirExprKind::IntLiteral(1))));
        assert!(kills_all(&s));
    }

    /// A plain `self.F = v` rebinds a length field through a field lvalue, which
    /// the walk cannot follow to the binding it changes.
    #[test]
    fn test_invalidates_all_guards_plain_field_store_kills() {
        let s = stmt_of(assign(
            self_field_target(),
            expr(HirExprKind::IntLiteral(1)),
        ));
        assert!(kills_all(&s));
    }

    /// `a[i] = v` changes an element, never a length, so the guards on `a` and
    /// `i` survive it. Reddens when the `Index` lvalue is added to the kill list.
    #[test]
    fn test_invalidates_all_guards_element_store_keeps_guards() {
        let s = stmt_of(assign(element_target(), expr(HirExprKind::IntLiteral(1))));
        assert!(!kills_all(&s));
    }

    /// A call that is only the value of an assignment still runs before the store
    /// lands, so the walk must reach an assignment's value. Reddens when the
    /// assignment arm stops descending.
    #[test]
    fn test_invalidates_all_guards_unresolved_call_in_assigned_value_kills() {
        let s = stmt_of(assign(HirLValue::Local(LocalId::new(1)), unresolved_call()));
        assert!(kills_all(&s));
    }

    /// A `super(...)` inside a nested block expression is still a base-class body
    /// of unknown effect. Reddens when the block expression is not descended into.
    #[test]
    fn test_invalidates_all_guards_super_call_inside_a_block_expression_kills() {
        let inner = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::SuperCall(HirSuperCall {
                    args: vec![],
                    base_ctor: None,
                }),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let s = stmt_of(HirExprKind::Block(Box::new(inner)));
        assert!(kills_all(&s));
    }

    /// A direct call to a function in the recognised pure set mutates nothing, so
    /// it keeps every guard. Reddens when the pure-set lookup is inverted.
    #[test]
    fn test_invalidates_all_guards_direct_call_to_a_pure_function_keeps_guards() {
        let accessor = FunctionId::new(4);
        let s = stmt_of_expr(direct_call(accessor));
        assert!(!invalidates_all_guards(
            &s,
            &HashSet::from([accessor]),
            &MethodTable::default()
        ));
    }

    /// Membership in the pure set is per function: a call to a different callee
    /// than the one recognised as pure still kills. Reddens when any non-empty
    /// pure set admits every call.
    #[test]
    fn test_invalidates_all_guards_call_to_a_non_pure_function_kills() {
        let s = stmt_of_expr(direct_call(FunctionId::new(5)));
        assert!(invalidates_all_guards(
            &s,
            &HashSet::from([FunctionId::new(4)]),
            &MethodTable::default()
        ));
    }

    /// An indirect call has no resolvable callee, so it kills even when the pure
    /// set is non-empty. Reddens when an unresolved target is read as pure.
    #[test]
    fn test_invalidates_all_guards_indirect_call_kills_despite_a_pure_set() {
        let s = stmt_of_expr(unresolved_call());
        assert!(invalidates_all_guards(
            &s,
            &HashSet::from([FunctionId::new(4)]),
            &MethodTable::default()
        ));
    }

    /// A store to a parameter rebinds that parameter, so it is reported as a write
    /// to `Binding::Param`. Reddens when the `Param` lvalue arm is dropped.
    #[test]
    fn test_assigned_bindings_param_store_writes_the_param() {
        let s = stmt_of(assign(
            HirLValue::Param(ParamId::new(1)),
            expr(HirExprKind::IntLiteral(0)),
        ));
        assert!(assigned_bindings(&s).contains(&Binding::Param(ParamId::new(1))));
    }

    /// A write nested in a call argument happens before the call, so it counts as
    /// a write of the statement. Reddens when the walk does not descend into call
    /// arguments.
    #[test]
    fn test_assigned_bindings_write_inside_a_call_argument_is_found() {
        let argument = expr(assign(
            HirLValue::Local(LocalId::new(9)),
            expr(HirExprKind::IntLiteral(1)),
        ));
        let call = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![argument],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }));
        assert!(assigned_bindings(&stmt_of_expr(call)).contains(&Binding::Local(LocalId::new(9))));
    }

    /// An element store writes no binding: the receiver and index are only read.
    /// Reddens when the `Index` arm reports its receiver as written.
    #[test]
    fn test_assigned_bindings_element_store_writes_no_binding() {
        let s = stmt_of(assign(element_target(), expr(HirExprKind::IntLiteral(1))));
        assert!(assigned_bindings(&s).is_empty());
    }

    /// An `if` condition that assigns a local is evaluated before the arm it
    /// selects, so the header scan must report that local. Reddens when the header
    /// scan skips the root expression.
    #[test]
    fn test_expression_assigned_bindings_header_write_is_found() {
        let header = expr(assign(
            HirLValue::Local(LocalId::new(4)),
            expr(HirExprKind::IntLiteral(1)),
        ));
        assert!(expression_assigned_bindings(&header).contains(&Binding::Local(LocalId::new(4))));
    }

    /// The header twin of the kill: a field store in an `if` condition drops every
    /// guard before the arm, while a local assignment in the same place does not.
    #[test]
    fn test_expression_invalidates_all_guards_header_field_store_kills_and_local_does_not() {
        let field_header = expr(assign(
            self_field_target(),
            expr(HirExprKind::IntLiteral(1)),
        ));
        let local_header = expr(assign(
            HirLValue::Local(LocalId::new(4)),
            expr(HirExprKind::IntLiteral(1)),
        ));
        assert!(expression_invalidates_all_guards(
            &field_header,
            &HashSet::new(),
            &MethodTable::default()
        ));
        assert!(!expression_invalidates_all_guards(
            &local_header,
            &HashSet::new(),
            &MethodTable::default()
        ));
    }

    /// A write to the index binding drops exactly the guards naming it; a guard on
    /// another index and receiver survives. Reddens when the retain drops every
    /// guard, or none.
    #[test]
    fn test_retain_surviving_write_to_index_drops_only_the_guard_naming_it() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(1, 2), len_guard(3, 4)];
            let s = stmt_of(assign(
                HirLValue::Local(LocalId::new(1)),
                expr(HirExprKind::IntLiteral(0)),
            ));
            lower.retain_surviving(&mut guards, &s);
            assert_eq!(
                guards.len(),
                1,
                "only the guard on the rewritten index dies"
            );
            assert!(matches!(guards[0].idx, Binding::Local(l) if l.0 == 3));
        });
    }

    /// A rebind of a guard's receiver drops that guard too: the length it bounds
    /// now belongs to a different container. Reddens when only the index is checked.
    #[test]
    fn test_retain_surviving_write_to_receiver_drops_the_guard_on_it() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(5, 6)];
            let s = stmt_of(assign(
                HirLValue::Local(LocalId::new(6)),
                expr(HirExprKind::IntLiteral(0)),
            ));
            lower.retain_surviving(&mut guards, &s);
            assert!(guards.is_empty());
        });
    }

    /// A field store may rewrite a length under any receiver, so it drops every
    /// guard, including ones naming bindings it never touches.
    #[test]
    fn test_retain_surviving_field_store_drops_every_guard() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(1, 2), len_guard(3, 4)];
            let s = stmt_of(assign(
                self_field_target(),
                expr(HirExprKind::IntLiteral(1)),
            ));
            lower.retain_surviving(&mut guards, &s);
            assert!(guards.is_empty());
        });
    }

    /// A call that may shrink a container, reached through no binding the guard
    /// names, still drops every guard. Reddens when the unresolved call is read as
    /// harmless.
    #[test]
    fn test_retain_surviving_unresolved_call_drops_every_guard() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(1, 2)];
            lower.retain_surviving(&mut guards, &stmt_of_expr(unresolved_call()));
            assert!(guards.is_empty());
        });
    }

    /// A call to a recognised pure accessor mutates nothing, so every guard
    /// survives it. Reddens when the pure set is not consulted by the retain door.
    #[test]
    fn test_retain_surviving_pure_accessor_call_keeps_every_guard() {
        let accessor = FunctionId::new(4);
        with_lower(HashSet::from([accessor]), |lower| {
            let mut guards = vec![len_guard(1, 2), len_guard(3, 4)];
            lower.retain_surviving(&mut guards, &stmt_of_expr(direct_call(accessor)));
            assert_eq!(guards.len(), 2);
        });
    }

    /// The header door: an `if` condition that rebinds a guard's index drops it
    /// before the arm it selects. Reddens when the header door does not reduce the
    /// guard set.
    #[test]
    fn test_retain_surviving_expr_header_write_drops_the_guard_it_names() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(1, 2), len_guard(3, 4)];
            let header = expr(assign(
                HirLValue::Local(LocalId::new(1)),
                expr(HirExprKind::IntLiteral(0)),
            ));
            lower.retain_surviving_expr(&mut guards, &header);
            assert_eq!(guards.len(), 1);
        });
    }

    /// An element store leaves every length guard standing: the length it bounds
    /// is unchanged. Reddens when the element store is treated as a field store.
    #[test]
    fn test_retain_surviving_element_store_keeps_the_guard() {
        with_lower(HashSet::new(), |lower| {
            let mut guards = vec![len_guard(1, 2)];
            let s = stmt_of(assign(element_target(), expr(HirExprKind::IntLiteral(1))));
            lower.retain_surviving(&mut guards, &s);
            assert_eq!(guards.len(), 1);
        });
    }
}
