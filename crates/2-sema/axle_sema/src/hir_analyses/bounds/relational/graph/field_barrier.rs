//! Field barriers — the constructs that could rebind a `self` field behind the
//! analysis's back.
//!
//! The class-invariant tiers and the grow-helper recognition trust a relation
//! over a `self` field only while nothing can rebind it unseen. A direct store is
//! seen by the write scan; what it cannot see is a callee handed the receiver or
//! a reference-typed binding, a closure that captured it, a launched task, a
//! suspension or a coroutine hand-off, or an escaping `&x`. This module answers
//! that one question, per expression subtree and per body.
//!
//! **Which way it errs**: an unclassified construct is a barrier or a kept check,
//! never a silently trusted relation — the node classification is exhaustive, so
//! a new expression kind must be placed explicitly. A call the caller cannot
//! resolve, or whose summary is absent or unproven, keeps the barrier.

use std::collections::{HashMap, HashSet};

use axle_hir::analysis::PurityInfo;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, ParamId};

use super::extract::{is_bare_binding, is_self_or_alias, self_alias_locals};
use crate::hir_analyses::relational::methods::MethodTable;

/// The stamped no-write proof a call's field barrier is lifted by.
///
/// A call is a barrier because it was *handed* the receiver or a reference
/// binding that may alias a tracked place — the scan cannot see whether the
/// callee rebinds a field through it. The `purity` analysis already answers
/// that for a resolved callee: a `memory_effect` that writes nothing, with
/// `no_free`, provably leaves every field alone. Reading that stamp lets the
/// barrier fall where it stood only for a missing proof — handing the receiver
/// to a callee proven to write nothing cannot rebind the field the guard names.
///
/// A callee the table does not resolve (an indirect call, a trait dispatch, a
/// builtin), one the purity pass declined to classify, or one whose `no_free`
/// is unproven keeps the barrier: the empty answer is the conservative one.
#[derive(Clone, Copy)]
pub(crate) struct WriteFacts<'a> {
    table: &'a MethodTable,
    purity: &'a HashMap<FunctionId, PurityInfo>,
}

impl<'a> WriteFacts<'a> {
    /// Pair the method table with the per-function purity summary the caller
    /// lifted off the program, so a call site can resolve its callee and read its
    /// stamped proof.
    pub(crate) fn new(
        table: &'a MethodTable,
        purity: &'a HashMap<FunctionId, PurityInfo>,
    ) -> WriteFacts<'a> {
        WriteFacts { table, purity }
    }

    /// `true` when `call` resolves to a function whose stamped summary proves it
    /// writes no memory and frees none — the one condition under which receiving
    /// the receiver or a reference argument cannot rebind a field.
    ///
    /// `no_free` is required beside `writes_nothing`: the memory-effect summary
    /// composes a direct callee's *reads*, but the free-ness of a nested callee
    /// travels only as `no_free`, so a read-shaped callee that frees the buffer a
    /// relation rests on is a barrier here.
    pub(crate) fn proves_no_write(&self, call: &HirCallExpr) -> bool {
        self.table
            .callee(call)
            .and_then(|fid| self.purity.get(&fid))
            .is_some_and(|p| p.memory_effect.writes_nothing() && p.no_free)
    }
}

/// `true` when an expression subtree contains a construct that could rebind a
/// `self` scalar / buffer-length field behind the analysis's back, invalidating
/// a class invariant (`keys.length == cap`, `mask == cap - 1`).
///
/// A call can only change `cap` / `mask` / a buffer's `.length` by
/// **rebinding** it (`self.cap = …`, `self.keys = malloc(…)`), which requires
/// the callee to receive the receiver itself — as the method receiver (lowered
/// to `args[0]`) or a direct argument. A bare binding of a **reference** type
/// (a handle or a buffer) passed as an argument counts too: it may alias a
/// tracked place (an alias the analysis did not prove) or be another instance
/// of the same class, so the callee could rebind a field the guard names. This
/// mirrors the store-side rule, which kills a field through any bare-binding
/// receiver (`lvalue_binding`).
///
/// A *scalar* binding is excluded — a value cannot alias an object — exactly as
/// a call handed only *field values* (`i8x16.load(self.meta, pos)` — both a
/// pointer field and an `i64` index) cannot rebind a scalar field or resize a
/// buffer, so it is **not** a field barrier: this is what lets a read-only
/// probe loop (`get`, `containsKey`) keep its `probed < cap` guard across its
/// SIMD calls.
///
/// An `Indirect` (closure) call is opaque — conservatively a barrier. So are
/// closure/lambda captures, a launch or a suspension (`spawn`, `await`, a
/// coroutine hand-off, which may run another task before the guarded access),
/// and an escaping `&x`.
///
/// A call the caller can resolve to a function whose stamped purity writes
/// nothing and frees none is not a barrier whatever it was handed — see
/// [`WriteFacts`].
pub(crate) fn contains_field_barrier<'a>(
    expr: &HirExpr,
    self_aliases: &'a HashSet<u32>,
    recv: Option<ParamId>,
    write_facts: Option<WriteFacts<'a>>,
) -> bool {
    let mut scan = FieldBarrierScan {
        found: false,
        self_aliases,
        recv,
        write_facts,
    };
    scan.visit_expr(expr);
    scan.found
}

/// `true` when `body` (statements + tail) contains a field barrier — a call /
/// closure / spawn / `&x` that could rebind a `self` field behind a
/// direct-store scan.
///
/// A grow helper whose body has one cannot be trusted to have a *complete*
/// `rebound` set (a sub-call could resize a buffer the direct scan never sees),
/// so its capacity-doubling exclusion set would be unsound — it is not
/// validated.
pub(crate) fn body_has_field_barrier(body: &HirBlock, recv: Option<ParamId>) -> bool {
    let aliases = self_alias_locals(body, recv);
    let mut walk = BodyBarrier {
        found: false,
        self_aliases: &aliases,
        recv,
    };
    walk_hir_block(&mut walk, body);
    walk.found
}

/// Whether evaluating `kind` may let another task run before the enclosing
/// statement completes — a task launch (`Spawn`, `AsyncBlock`), a suspension
/// (`Await`, `AwaitTimeout`), or a registration with the runtime scheduler
/// (`CoroCreate`, `JoinCreate`).
///
/// The one table two independent guards classify by: the field-barrier scan
/// here and the conditional-fault guard-kill walk. A form that hands off
/// control in one hands it off in the other, so the list is written once and
/// the two cannot drift.
///
/// Exhaustive, with no wildcard: a new expression kind is a compile error here
/// until it is placed. A hand-off left out lets a stale guard through on both
/// sides — for the class invariants, a field relation read as still true; for
/// the conditional-fault guards, an out-of-bounds access.
pub(crate) fn hands_off_to_another_task(kind: &HirExprKind) -> bool {
    match kind {
        HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_) => true,
        HirExprKind::Call(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => false,
    }
}

/// The statement-level walk behind [`body_has_field_barrier`].
struct BodyBarrier<'a> {
    found: bool,
    self_aliases: &'a HashSet<u32>,
    recv: Option<ParamId>,
}

impl HirVisit for BodyBarrier<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        // No write facts: a grow helper's `rebound` set must be *complete*, so a
        // call that only ever reads is still conservatively kept here — its reads
        // are not what the completeness question is about, and `None` is the
        // direction that keeps a check.
        if !self.found && contains_field_barrier(e, self.self_aliases, self.recv, None) {
            self.found = true;
        }
        // `contains_field_barrier` already recurses; do not descend again.
    }
}

/// The subtree walk behind [`contains_field_barrier`].
struct FieldBarrierScan<'a> {
    found: bool,
    self_aliases: &'a HashSet<u32>,
    recv: Option<ParamId>,
    /// The stamped no-write proofs, when the caller has them. `None` keeps every
    /// call a barrier — the conservative direction, and what a build path with no
    /// purity table (the invariant-verification tier) passes.
    write_facts: Option<WriteFacts<'a>>,
}

impl FieldBarrierScan<'_> {
    /// Whether this call may rebind a `self` field: an opaque target, or one
    /// handed the receiver / a reference binding, unless the callee is proven to
    /// write and free nothing.
    ///
    /// An `Indirect` call is opaque — it is a barrier however its arguments read.
    /// A direct callee whose stamped summary writes nothing and frees nothing is
    /// not a barrier whatever it was handed: it provably cannot rebind a field.
    ///
    /// Otherwise the argument test decides — the receiver or a reference-typed
    /// bare binding may alias a tracked place the callee rebinds.
    fn call_hands_over_self(&self, call: &HirCallExpr) -> bool {
        if matches!(call.target, HirCallTarget::Indirect(_)) {
            return true;
        }
        // A callee proven to write nothing and free nothing cannot rebind a field
        // through the receiver or a reference argument, so the barrier it would
        // otherwise be is lifted — the proof is the whole standing of the call.
        if self.write_facts.is_some_and(|f| f.proves_no_write(call)) {
            return false;
        }
        call.args.iter().any(|arg| {
            is_self_or_alias(arg, self.self_aliases, self.recv)
                || (is_bare_binding(arg) && arg.ty.is_escapable_ref())
        })
    }

    /// Whether this one node, not its subtree, may rebind a `self` field.
    ///
    /// A call can rebind a field by receiving the receiver itself or any
    /// reference-typed bare binding (a possible unseen alias); a closure /
    /// lambda capture or an escaping `&x` can too.
    ///
    /// A control hand-off — a launch, a suspension or a scheduler registration
    /// — may run another task that rebinds a field the guard still names, so
    /// those kinds are barriers on the one list [`hands_off_to_another_task`]
    /// holds. No other kind touches foreign state.
    fn is_barrier(&self, kind: &HirExprKind) -> bool {
        match kind {
            HirExprKind::Call(call) => self.call_hands_over_self(call),
            HirExprKind::Lambda(_) | HirExprKind::Closure(_) | HirExprKind::AddrOf(_) => true,
            // Every other kind is a barrier only if it hands control to another
            // task; the classifier above decides that, and is exhaustive.
            other => hands_off_to_another_task(other),
        }
    }
}

impl HirVisit for FieldBarrierScan<'_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        if self.is_barrier(&e.kind) {
            self.found = true;
        }
        walk_hir_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::analysis::{MemoryEffect, PurityInfo};
    use axle_hir::{
        CallEffect, FunctionId, HirAssignExpr, HirAwait, HirAwaitTimeout, HirBlock, HirCallExpr,
        HirCallTarget, HirCoroCreate, HirExpr, HirExprKind, HirFunction, HirJoinCreate, HirLValue,
        HirNodeId, HirProgram, HirSpawn, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId,
        ParamId, SpawnRuntime, TypeId, UnwindEdge,
    };

    use super::{
        body_has_field_barrier, contains_field_barrier, hands_off_to_another_task, WriteFacts,
    };
    use crate::hir_analyses::relational::graph::extract::self_alias_locals;
    use crate::hir_analyses::relational::methods::MethodTable;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn self_alias_call(arg: HirExpr) -> HirExpr {
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![arg],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }))
    }

    /// `let r = self; f(r)` — the call must be a field barrier even though its
    /// argument is a bare `Local`, not the syntactic `self`. Without the alias
    /// set the barrier is missed, so a call that can rebind `self`'s fields
    /// leaves the field relations alive — a silent OOB. The two assertions pin
    /// the fix: alias-aware = barrier, alias-blind = not.
    #[test]
    fn test_self_alias_call_is_a_field_barrier_but_only_when_alias_tracked() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(7),
                name: "r".into(),
                ty: HirType::I64,
                init: Some(node(HirExprKind::SelfExpr)),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![decl], Span::dummy());
        let aliases = self_alias_locals(&body, Some(ParamId::new(0)));
        assert!(
            aliases.contains(&7),
            "`let r = self` must mark `r` a self alias"
        );

        let call = self_alias_call(local(7));
        assert!(
            contains_field_barrier(&call, &aliases, Some(ParamId::new(0)), None),
            "a call passing a self alias must be a field barrier"
        );
        assert!(
            !contains_field_barrier(&call, &HashSet::new(), Some(ParamId::new(0)), None),
            "alias-blind detection misses it — proves the alias set is load-bearing"
        );
    }

    /// A free function's parameter is `Param(0)` and it has no receiver, so the
    /// receiver-aware `is_self` does not read it as `self`. A reference-typed
    /// bare binding passed to a call must still be a field barrier: it may alias
    /// a tracked place the callee could rebind. Without the binding rule the call
    /// is not a barrier and a relation seeded on the parameter outlives the fact
    /// it rested on.
    #[test]
    fn test_a_call_passing_a_reference_binding_is_a_field_barrier() {
        let handle_ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            handle_ty,
            HirExprKind::Param(ParamId::new(0)),
        );
        assert!(
            contains_field_barrier(&self_alias_call(arg), &HashSet::new(), None, None),
            "a call receiving a reference-typed parameter must be a field barrier"
        );
    }

    /// A scalar binding passed to a call cannot rebind a field, so it stays a
    /// non-barrier: the gate is the argument's *type*, not the binding's kind.
    /// This is what keeps a SIMD probe's `probed < cap` guard across its
    /// `i8x16.load(self.meta, pos)` call (`pos` an `i64`).
    #[test]
    fn test_a_call_passing_a_scalar_binding_is_not_a_field_barrier() {
        assert!(
            !contains_field_barrier(&self_alias_call(local(3)), &HashSet::new(), None, None),
            "an `i64` argument cannot alias a field"
        );
    }

    /// Transitive: `let r = self; let s = r;` — `s` aliases `self` too, so a
    /// call passing `s` is a barrier.
    #[test]
    fn test_self_alias_is_transitive_through_a_second_binding() {
        let mk = |dst: u32, init: HirExpr| {
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(dst),
                    name: format!("v{dst}"),
                    ty: HirType::I64,
                    init: Some(init),
                    mutability: Mutability::Immutable,
                }),
                Span::dummy(),
            )
        };
        let body = HirBlock::new(
            vec![mk(7, node(HirExprKind::SelfExpr)), mk(8, local(7))],
            Span::dummy(),
        );
        let aliases = self_alias_locals(&body, Some(ParamId::new(0)));
        assert!(
            aliases.contains(&8),
            "`let mut s = r` inherits `r`'s self-alias"
        );
        assert!(contains_field_barrier(
            &self_alias_call(local(8)),
            &aliases,
            Some(ParamId::new(0)),
            None
        ));
    }

    /// A suspension or a coroutine hand-off lets another task run and rebind a
    /// `self` field the guard still names, so the walk must keep the check.
    /// These kinds are reachable from a modelled (sync) body — a sync `fn` that
    /// calls an `async fn` carries the `CoroCreate` `async_lowering` mints — so
    /// the field relations of that body must die at the node.
    #[test]
    fn test_suspension_and_coroutine_handoff_are_field_barriers() {
        let kinds = [
            HirExprKind::Await(HirAwait {
                future: Box::new(local(0)),
                unwind: UnwindEdge::default(),
            }),
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(local(0)),
                millis: Box::new(node(HirExprKind::IntLiteral(1))),
                unwind: UnwindEdge::default(),
            }),
            HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: TypeId::new(1),
                args: Vec::new(),
            }),
        ];
        for kind in kinds {
            assert!(
                contains_field_barrier(&node(kind), &HashSet::new(), Some(ParamId::new(0)), None),
                "a suspension / coroutine hand-off can rebind a `self` field behind the guard"
            );
        }
    }

    /// A call handed a reference binding is lifted from a barrier exactly when the
    /// callee's stamped purity proves it writes nothing and frees nothing. The
    /// three assertions pin the reading: the same call is a barrier with no facts,
    /// still a barrier with a writing callee, and a non-barrier only with the
    /// proven-no-write summary. Without the fact the barrier must stand, or a
    /// callee that writes through the reference would leave a stale field relation
    /// alive — the silent OOB the whole scan exists to prevent.
    #[test]
    fn test_a_call_to_a_proven_no_write_callee_is_not_a_field_barrier() {
        let fid = FunctionId::new(0);
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            id: fid,
            ..Default::default()
        });
        let table = MethodTable::build(&program);

        let handle_ty = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let arg = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            handle_ty,
            HirExprKind::Param(ParamId::new(0)),
        );
        let call = self_alias_call(arg);

        assert!(
            contains_field_barrier(&call, &HashSet::new(), None, None),
            "with no facts a reference-binding call stays a barrier"
        );

        let pure = HashMap::from([(
            fid,
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        )]);
        assert!(
            !contains_field_barrier(
                &call,
                &HashSet::new(),
                None,
                Some(WriteFacts::new(&table, &pure))
            ),
            "a callee proven to write and free nothing cannot rebind a field"
        );

        let writing = HashMap::from([(
            fid,
            PurityInfo {
                memory_effect: MemoryEffect::Unknown,
                no_free: true,
                no_sync: true,
            },
        )]);
        assert!(
            contains_field_barrier(
                &call,
                &HashSet::new(),
                None,
                Some(WriteFacts::new(&table, &writing))
            ),
            "a callee that may write keeps the barrier"
        );
    }

    /// A reference-typed binding, the shape a call may alias a field through.
    fn handle_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn statement(kind: HirExprKind) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(node(kind)), Span::dummy())
    }

    /// A launched task passed as a call argument runs before the call returns, so
    /// the scan must reach into an argument rather than stop at the call. Reddens
    /// when the call arm does not walk its arguments.
    #[test]
    fn test_field_barrier_spawn_nested_in_a_call_argument_is_a_barrier() {
        let spawn = node(HirExprKind::Spawn(HirSpawn::launch(
            Box::new(node(HirExprKind::IntLiteral(1))),
            SpawnRuntime::Task,
        )));
        let call = node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![spawn],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        assert!(contains_field_barrier(&call, &HashSet::new(), None, None));
    }

    /// An `async` block starts a task that may run before the guarded access.
    /// Reddens when `AsyncBlock` leaves the hand-off list.
    #[test]
    fn test_field_barrier_async_block_is_a_barrier() {
        let block = node(HirExprKind::AsyncBlock(Box::new(HirBlock::new(
            vec![],
            Span::dummy(),
        ))));
        assert!(contains_field_barrier(&block, &HashSet::new(), None, None));
    }

    /// Creating a join registers work with the scheduler, which may run it at once.
    /// Reddens when `JoinCreate` leaves the hand-off list.
    #[test]
    fn test_field_barrier_join_create_is_a_barrier() {
        let join = node(HirExprKind::JoinCreate(HirJoinCreate::new(
            Box::new(node(HirExprKind::IntLiteral(1))),
            HirType::I64,
        )));
        assert!(contains_field_barrier(&join, &HashSet::new(), None, None));
    }

    /// `&x` hands out a write the scan cannot follow, so it is a barrier even with
    /// no call in sight. Reddens when the `AddrOf` arm is removed.
    #[test]
    fn test_field_barrier_address_of_is_a_barrier_without_any_call() {
        let addr = node(HirExprKind::AddrOf(Box::new(local(3))));
        assert!(contains_field_barrier(&addr, &HashSet::new(), None, None));
    }

    /// An indirect call is opaque: its callee is unknown, so it stays a barrier
    /// whatever its arguments are, even with a purity table in hand. Reddens when
    /// the `Indirect` short-circuit is dropped, since its scalar arguments would
    /// then read as harmless.
    #[test]
    fn test_field_barrier_indirect_call_is_a_barrier_whatever_its_arguments_are() {
        let call = node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Indirect(Box::new(local(3))),
            args: vec![local(4)],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        let table = MethodTable::default();
        let pure = HashMap::new();
        assert!(contains_field_barrier(&call, &HashSet::new(), None, None));
        assert!(contains_field_barrier(
            &call,
            &HashSet::new(),
            None,
            Some(WriteFacts::new(&table, &pure))
        ));
    }

    /// A proven no-write callee that may still free is not lifted: `no_free` is
    /// the other half of the proof. Reddens when `proves_no_write` drops `no_free`.
    #[test]
    fn test_field_barrier_writes_nothing_without_no_free_keeps_the_barrier() {
        let fid = FunctionId::new(0);
        let table = MethodTable::default();
        let pure = HashMap::from([(
            fid,
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: false,
                no_sync: true,
            },
        )]);
        let call = self_alias_call(handle_local(7));
        assert!(contains_field_barrier(
            &call,
            &HashSet::new(),
            None,
            Some(WriteFacts::new(&table, &pure))
        ));
    }

    /// The no-write proof belongs to the callee it names: a proof for function 0
    /// does not lift the barrier of a call to function 1. Reddens when the lookup
    /// ignores the callee id.
    #[test]
    fn test_field_barrier_no_write_proof_for_another_callee_keeps_the_barrier() {
        let table = MethodTable::default();
        let pure = HashMap::from([(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        )]);
        let call = node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(1)),
            args: vec![handle_local(7)],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }));
        assert!(contains_field_barrier(
            &call,
            &HashSet::new(),
            None,
            Some(WriteFacts::new(&table, &pure))
        ));
    }

    /// `self` as an argument can rebind a field only when there is a receiver to
    /// call it: without one, `SelfExpr` names nothing. Reddens when `is_self` stops
    /// consulting the receiver.
    #[test]
    fn test_field_barrier_self_argument_is_a_barrier_only_with_a_receiver() {
        let call = self_alias_call(node(HirExprKind::SelfExpr));
        assert!(contains_field_barrier(
            &call,
            &HashSet::new(),
            Some(ParamId::new(0)),
            None
        ));
        assert!(!contains_field_barrier(&call, &HashSet::new(), None, None));
    }

    /// A bare `Local` of a reference type is a possible alias, exactly as a bare
    /// `Param` is. Reddens when `is_bare_binding` admits only parameters.
    #[test]
    fn test_field_barrier_bare_handle_local_argument_is_a_barrier() {
        let call = self_alias_call(handle_local(7));
        assert!(contains_field_barrier(&call, &HashSet::new(), None, None));
    }

    /// The hand-off list is exactly the six control transfers: a launch, an async
    /// block, two suspensions, a coroutine and a join. Reddens when one is dropped,
    /// and when a plain value or a block is read as a hand-off.
    #[test]
    fn test_hands_off_to_another_task_names_exactly_the_control_transfers() {
        let transfers = [
            HirExprKind::Spawn(HirSpawn::launch(
                Box::new(node(HirExprKind::IntLiteral(1))),
                SpawnRuntime::Task,
            )),
            HirExprKind::AsyncBlock(Box::new(HirBlock::new(vec![], Span::dummy()))),
            HirExprKind::Await(HirAwait {
                future: Box::new(local(0)),
                unwind: UnwindEdge::default(),
            }),
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(local(0)),
                millis: Box::new(node(HirExprKind::IntLiteral(1))),
                unwind: UnwindEdge::default(),
            }),
            HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: TypeId::new(1),
                args: Vec::new(),
            }),
            HirExprKind::JoinCreate(HirJoinCreate::new(
                Box::new(node(HirExprKind::IntLiteral(1))),
                HirType::I64,
            )),
        ];
        for kind in &transfers {
            assert!(hands_off_to_another_task(kind));
        }
        let plain = [
            HirExprKind::IntLiteral(1),
            HirExprKind::NullLiteral,
            HirExprKind::SelfExpr,
            HirExprKind::Block(Box::new(HirBlock::new(vec![], Span::dummy()))),
        ];
        for kind in &plain {
            assert!(!hands_off_to_another_task(kind));
        }
    }

    /// A barrier in a body's tail expression is part of the body. Reddens when the
    /// body walk ignores `result`.
    #[test]
    fn test_body_has_field_barrier_finds_a_barrier_in_the_tail_expression() {
        let mut body = HirBlock::new(vec![], Span::dummy());
        body.result = Some(Box::new(self_alias_call(handle_local(7))));
        assert!(body_has_field_barrier(&body, None));
    }

    /// A barrier in a statement of the body is found too. Reddens when the body
    /// walk skips the statements.
    #[test]
    fn test_body_has_field_barrier_finds_a_barrier_in_a_statement() {
        let body = HirBlock::new(
            vec![statement(HirExprKind::AddrOf(Box::new(local(3))))],
            Span::dummy(),
        );
        assert!(body_has_field_barrier(&body, None));
    }

    /// A body of scalar arithmetic and reads has no barrier, so its relations stand.
    /// Reddens when a scalar argument is read as a barrier.
    #[test]
    fn test_body_has_field_barrier_is_false_for_a_scalar_body() {
        let mut body = HirBlock::new(vec![statement_call_with_scalar_argument()], Span::dummy());
        body.result = Some(Box::new(node(HirExprKind::IntLiteral(0))));
        assert!(!body_has_field_barrier(&body, None));
    }

    fn statement_call_with_scalar_argument() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(self_alias_call(local(3))),
            Span::dummy(),
        )
    }

    /// A suspension on the right-hand side of an assignment is reached through the
    /// assignment, so the store does not hide it. Reddens when the assignment arm
    /// stops descending into its value.
    #[test]
    fn test_field_barrier_suspension_in_an_assigned_value_is_a_barrier() {
        let assigned = node(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(1)),
            value: Box::new(node(HirExprKind::Await(HirAwait {
                future: Box::new(local(0)),
                unwind: UnwindEdge::default(),
            }))),
        }));
        assert!(contains_field_barrier(
            &assigned,
            &HashSet::new(),
            None,
            None
        ));
    }
}
