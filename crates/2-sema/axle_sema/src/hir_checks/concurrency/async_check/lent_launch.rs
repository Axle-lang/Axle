//! A task launched with a value its frame still owns, whose handle leaves the
//! frame (**E0769**).
//!
//! A launch that cannot take an argument over — the frame still names it, or
//! the target may hand back a value naming it (`fn child(h : Holder) : Node {
//! return h.n; }`) — leaves it [`ArgHandover::Lent`]: the frame keeps it and
//! owns it. That is sound only while the frame is still there to await the
//! handle first. A handle that leaves — returned, stored outside the frame's
//! locals, put in a struct, handed to a callee that keeps it — is awaited after
//! the frame is gone, while the task may still read what the frame owns.
//!
//! The fact read here is the launch's handover stamp, not a release statement.
//! `drop_insertion` withholds a lent argument's release while a handle that may
//! name it escapes the frame — so an abandoned handle leaks rather than frees
//! under a live task — which is precisely the shape this check exists for.
//! Keying on a release statement therefore silenced the refusal on every
//! leaving handle; reading [`ArgHandover::Lent`] reads the fact itself.
//!
//! A handle that **never leaves** is refused too when some path out of the
//! function — an early `return`, a `throw`, the end of the body — reaches it
//! without the binding being read: it dies with the frame, nobody joins the
//! task, and the frame releases what the task still reads.
//!
//! A direct call to an `async fn` is a launch as well. The coroutine frame it
//! builds keeps a pointer to a caller-owned argument for as long as the handle
//! lives, and when the result may name that argument the frame cannot be given
//! it — the predicate `drop_insertion` uses to leave the argument with the
//! caller.
//!
//! Entry: one user function after the escape pass (its launches carry their
//! handover) and `drop_insertion` (the freshness stamps the call proofs read).
//! Exit: one E0769 per leaving site and lent local, and one per lent local an
//! abandoned handle borrows. Read-only.
//!
//! Which way it errs: a lent local whose handle leaves is refused even when the
//! frame may not own it — the handles are traced flow-insensitively — so the
//! failure is a rejected program, never a dangling read. A handle reached
//! through a field is not refused, nor one read anywhere before the exit.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    naming, ArgHandover, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram,
    HirSpawn, HirStmt, HirStmtKind, HirType, LocalId, SpawnRuntime, TypeId,
};

use axle_hir_facts::ownership::reclaim::can_carry_storage;
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::ownership::strings::OwnedStringProducers;
use axle_hir_facts::place::alias::peel_transparent;
use axle_hir_facts::place::root::{root_binding_of_expr, RootBinding};

use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::{
    result_may_borrow_arguments, CalleeVerdicts, ResultProofs,
};
use crate::hir_analyses::shared::handle_flow;
use crate::hir_checks::exceptions::handle_origins::{carries_handle, HandleOrigins, LaunchOrigins};

/// What a launch is read under, derived once for the whole program.
pub(super) struct LaunchFacts<'a> {
    ownership: &'a OwnershipFacts,
    /// The classes whose instances are a registry index, not storage.
    handle_classes: &'a HashSet<TypeId>,
    strings: OwnedStringProducers,
    callees: CalleeVerdicts,
}

impl<'a> LaunchFacts<'a> {
    pub(super) fn build(program: &'a HirProgram, ownership: &'a OwnershipFacts) -> Self {
        Self {
            ownership,
            handle_classes: &program.stdlib_handle_classes,
            strings: OwnedStringProducers::build(program),
            callees: CalleeVerdicts::from_stamps(program),
        }
    }

    fn proofs(&self) -> ResultProofs<'_> {
        ResultProofs {
            ownership: self.ownership,
            strings: &self.strings,
            callees: &self.callees,
        }
    }

    /// Whether argument `index` of `target`, of type `ty`, stays with the
    /// caller while the coroutine frame of the call keeps reading it.
    ///
    /// The callee captures it only because it is `async`: a parameter it takes
    /// with `own` or parks somewhere is the callee's to release, a `Shared<T>`
    /// is co-owned and a handle class is an index — each answered by
    /// [`OwnershipFacts::retains_arg`], which is what the caller's release
    /// reads as well.
    fn async_frame_borrows(&self, target: &HirCallTarget, index: usize, ty: &HirType) -> bool {
        let names_handle = ty
            .sole_owned_class_id()
            .is_some_and(|id| self.handle_classes.contains(&id));
        can_carry_storage(ty)
            && !ty.is_strong_refcounted()
            && !names_handle
            && self.ownership.retains_arg_async(target, index)
            && !self.ownership.retains_arg(target, index)
    }
}

/// Refuse every handle of `f` that leaves the frame, or dies with it, while its
/// task borrows a local the frame keeps.
pub(super) fn run(facts: &LaunchFacts<'_>, errors: &mut Vec<SemanticError>, f: &HirFunction) {
    let launches = LentLaunches { facts };
    let origins = HandleOrigins::traced(&launches, f);
    let mut leaving = LeavingHandles {
        launches: &launches,
        origins: &origins,
        facts,
        f,
        errors,
        refused: HashSet::new(),
    };
    leaving.visit_block(&f.body);
    // The tail is the function's value, so it leaves like a `return`.
    if carries_handle(&f.return_type) {
        if let Some(tail) = &f.body.result {
            leaving.leaving(tail);
        }
    }
    leaving.abandoned();
}

/// What a task launch stands for here: the locals it borrows.
struct LentLaunches<'a> {
    facts: &'a LaunchFacts<'a>,
}

impl LaunchOrigins for LentLaunches<'_> {
    type Origin = LocalId;

    /// Read off the launch's handover stamp.
    fn of_spawn(&self, spawn: &HirSpawn, out: &mut HashSet<LocalId>) {
        if !matches!(spawn.runtime, SpawnRuntime::Task) {
            return;
        }
        for (index, arg) in spawn.launch_args().iter().enumerate() {
            if !matches!(spawn.arg_handover(index), ArgHandover::Lent)
                || !can_carry_storage(&arg.ty)
            {
                continue;
            }
            if let Some(RootBinding::Local(id)) = root_binding_of_expr(peel_transparent(arg)) {
                out.insert(LocalId::new(id));
            }
        }
    }

    /// A direct call to an `async fn` carries no handover stamp, so the
    /// arguments the caller keeps are derived from the same two facts the
    /// caller's release is: the callee captures the argument only for being
    /// `async`, and its result may name storage the argument owns.
    fn of_future_call(&self, expr: &HirExpr, call: &HirCallExpr, out: &mut HashSet<LocalId>) {
        let hands_over = self.facts.proofs().launched_hands_over(expr);
        if !result_may_borrow_arguments(&expr.ty, hands_over) {
            return;
        }
        for (index, arg) in call.args.iter().enumerate() {
            if !self.facts.async_frame_borrows(&call.target, index, &arg.ty) {
                continue;
            }
            if let Some(RootBinding::Local(id)) = root_binding_of_expr(peel_transparent(arg)) {
                out.insert(LocalId::new(id));
            }
        }
    }
}

/// Finds where a traced handle leaves the frame, or is left behind by it, and
/// refuses it.
struct LeavingHandles<'a> {
    launches: &'a LentLaunches<'a>,
    origins: &'a HandleOrigins<LocalId>,
    facts: &'a LaunchFacts<'a>,
    f: &'a HirFunction,
    errors: &'a mut Vec<SemanticError>,
    /// The borrowed locals already refused, so a local is named once however
    /// many ways its task is lost.
    refused: HashSet<LocalId>,
}

impl LeavingHandles<'_> {
    /// `value` leaves the frame: refuse every borrowed local its handles reach.
    fn leaving(&mut self, value: &HirExpr) {
        if !carries_handle(&value.ty) {
            return;
        }
        let mut borrowed: Vec<LocalId> = self
            .origins
            .reached(self.launches, value)
            .into_iter()
            .collect();
        borrowed.sort();
        for local in borrowed {
            if !self.refused.insert(local) {
                continue;
            }
            let name = self.local_name(local);
            self.errors
                .push(SemanticError::task_borrows_a_value_its_frame_frees(
                    &name, value.span,
                ));
        }
    }

    /// Refuse every borrowed local behind a handle that some path out of the
    /// function never reads.
    fn abandoned(&mut self) {
        let (origins, launches) = (self.origins, self.launches);
        let marks = |value: &HirExpr| {
            carries_handle(&value.ty) && !origins.reached(launches, value).is_empty()
        };
        let mut handles: Vec<LocalId> =
            handle_flow::handles_unread_at_exit(self.f, &marks, handle_flow::Unread::SomePath)
                .into_iter()
                .collect();
        handles.sort();
        for handle in handles {
            let mut borrowed: Vec<LocalId> = origins.of_local(handle).collect();
            borrowed.sort();
            for local in borrowed {
                if !self.refused.insert(local) {
                    continue;
                }
                let name = self.local_name(local);
                let span = self.local_span(handle);
                self.errors
                    .push(SemanticError::task_handle_abandoned_while_borrowing(
                        &name, span,
                    ));
            }
        }
    }

    fn local_span(&self, local: LocalId) -> Span {
        self.f
            .locals
            .iter()
            .find(|l| l.id == local)
            .map_or(self.f.span, |l| l.span)
    }

    fn local_name(&self, local: LocalId) -> String {
        self.f
            .locals
            .iter()
            .find(|l| l.id == local)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| naming::fallback_local_label(local.0))
    }

    /// The arguments a callee keeps past its return — an `async` callee keeps
    /// every one in its frame.
    fn kept_call_args(&mut self, call: &HirCallExpr) {
        for (index, arg) in call.args.iter().enumerate() {
            if self.facts.ownership.retains_arg_async(&call.target, index) {
                self.leaving(arg);
            }
        }
    }

    /// The arguments a constructor keeps; a class with no constructor to read
    /// keeps them all.
    fn kept_ctor_args(&mut self, alloc: &HirExpr) {
        let class = alloc.allocation_ctor_type();
        for (index, arg) in alloc.allocation_args().unwrap_or(&[]).iter().enumerate() {
            let kept = match class {
                Some(class) => self.facts.ownership.ctor_retains_arg(class.0, index),
                None => true,
            };
            if kept {
                self.leaving(arg);
            }
        }
    }
}

impl HirVisit for LeavingHandles<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.leaving(value);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(call) => self.kept_call_args(call),
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.kept_ctor_args(expr),
            HirExprKind::Assign(a) => {
                if a.target.local_root().is_none() {
                    self.leaving(&a.value);
                }
            }
            // A struct's fields are read back through field reads, which no
            // origin follows.
            HirExprKind::StructInit(s) => {
                for field in &s.fields {
                    self.leaving(&field.value);
                }
            }
            // Kept in the frame, consumed, or holding no handle of its own: the
            // origins follow what reaches a local through them.
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::Compound(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    // The constructor takes `n` `own`: a class-typed value parked in a field is
    // a transfer (E0513 refuses a bare borrow), and the sample corpus states
    // the same. The handover under test is `child`'s borrowed parameter.
    const HOLDER: &str = "class Node {\n\
                              pub(file) v : i32;\n\
                              constructor(v : i32) { self.v = v; }\n\
                          }\n\
                          class Holder {\n\
                              pub(file) n : Node;\n\
                              constructor(own n : Node) { self.n = n; }\n\
                          }\n\
                          fn makeHolder(v : i32) : Holder { return new Holder(new Node(v)); }\n\
                          fn child(h : Holder) : Node { return h.n; }\n";

    fn e0769_count(body: &str) -> usize {
        let (_hir, errors) = analyze_code_recovering(&format!("{HOLDER}{body}"));
        errors.iter().filter(|e| e.code == ErrorCode::E0769).count()
    }

    /// The task reads `h` through the value it hands back, the frame frees `h`
    /// at its exit, and the handle is awaited by the caller after that.
    #[test]
    fn test_lent_launch_returned_handle_emits_e0769() {
        let body = "fn start() : Future<Node> {\n\
                        let h : Holder = makeHolder(1);\n\
                        return spawn child(h);\n\
                    }\n\
                    fn main() : i32 { let mut n : Node = await start(); return n.v - 1; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// The handle is parked in a frame local and then returned: the frame
    /// still frees `h` at its exit, and the handle leaves through the local.
    #[test]
    fn test_lent_launch_handle_returned_through_a_local_emits_e0769() {
        let body = "fn start() : Future<Node> {\n\
                        let h : Holder = makeHolder(4);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        return f;\n\
                    }\n\
                    fn main() : i32 { let mut n : Node = await start(); return n.v - 4; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// Through a local and into an array the caller holds: the handle leaves
    /// just the same.
    #[test]
    fn test_lent_launch_handle_stored_in_a_callers_array_emits_e0769() {
        let body = "fn park(fs : Future<Node>[]) {\n\
                        let h : Holder = makeHolder(2);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        fs[0] = f;\n\
                    }\n\
                    fn main() : i32 { return 0; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// [`e0769_count`] over a fixture that imports `Async`, which a `use`
    /// cannot do after a declaration.
    fn e0769_count_async(body: &str) -> usize {
        let source = format!("use std::concurrent::Async;\n{HOLDER}{ASYNC_BODY}{body}");
        let (_hir, errors) = analyze_code_recovering(&source);
        errors.iter().filter(|e| e.code == ErrorCode::E0769).count()
    }

    /// An `async fn` whose result names its argument, and one whose result is
    /// minted by the call.
    const ASYNC_BODY: &str = "async fn aliasing(h : Holder) : Node {\n\
                                  await Async::sleep(1);\n\
                                  return h.n;\n\
                              }\n\
                              async fn minting(h : Holder) : Node {\n\
                                  await Async::sleep(1);\n\
                                  return new Node(h.n.v);\n\
                              }\n";

    /// The coroutine frame of a direct call keeps a pointer to `h`; the handle
    /// is returned, so it is awaited after `h`'s owner is gone.
    #[test]
    fn test_lent_launch_direct_async_call_returned_emits_e0769() {
        let body = "fn escape() : Future<Node> {\n\
                        let h : Holder = makeHolder(4);\n\
                        return aliasing(h);\n\
                    }\n\
                    fn main() : i32 { let mut n : Node = await escape(); return n.v - 4; }\n";
        assert_eq!(e0769_count_async(body), 1);
    }

    /// The same call awaited before the frame exits: `h` is still there.
    #[test]
    fn test_lent_launch_direct_async_call_awaited_in_its_frame_is_clean() {
        let body = "fn here() : i32 {\n\
                        let h : Holder = makeHolder(4);\n\
                        let mut n : Node = await aliasing(h);\n\
                        return n.v;\n\
                    }\n\
                    fn main() : i32 { return here() - 4; }\n";
        assert_eq!(e0769_count_async(body), 0);
    }

    /// The control that bounds the refusal: a result the call mints names none
    /// of the arguments, so the frame takes the argument over and nothing is
    /// borrowed from the caller.
    #[test]
    fn test_lent_launch_direct_async_call_minting_its_result_is_clean() {
        let body = "fn escape() : Future<Node> {\n\
                        let h : Holder = makeHolder(5);\n\
                        return minting(h);\n\
                    }\n\
                    fn main() : i32 { let mut n : Node = await escape(); return n.v - 5; }\n";
        assert_eq!(e0769_count_async(body), 0);
    }

    /// An early `return` between the launch and the `await`: the frame frees
    /// `h` while the task, joined by no one, may still read it.
    #[test]
    fn test_lent_launch_abandoned_on_an_early_return_emits_e0769() {
        let body = "fn early(skip : bool) : i32 {\n\
                        let h : Holder = makeHolder(1);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        if (skip) { return 0; }\n\
                        let mut n : Node = await f;\n\
                        return n.v;\n\
                    }\n\
                    fn main() : i32 { return early(false) - 1; }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// A `throw` outside every `try` leaves the frame just as a `return` does.
    #[test]
    fn test_lent_launch_abandoned_by_a_throw_emits_e0769() {
        let body = "exception Boom : IOException {\n\
                        constructor(message : string) { super(message); }\n\
                    }\n\
                    fn thrower(fail : bool) : i32 ! Boom {\n\
                        let h : Holder = makeHolder(1);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        if (fail) { throw Boom(\"x\"); }\n\
                        let mut n : Node = await f;\n\
                        return n.v;\n\
                    }\n\
                    fn main() : i32 { return 0; }\n";
        let (_hir, errors) = analyze_code_recovering(&format!("{HOLDER}{body}"));
        let found: Vec<_> = errors.iter().map(|e| e.code).collect();
        assert_eq!(
            found.iter().filter(|c| **c == ErrorCode::E0769).count(),
            1,
            "{found:?}"
        );
    }

    /// A handle nothing reads before the end of the body dies with its frame.
    #[test]
    fn test_lent_launch_abandoned_at_the_end_of_the_body_emits_e0769() {
        let body = "fn dropped() : i32 {\n\
                        let h : Holder = makeHolder(3);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        return 0;\n\
                    }\n\
                    fn main() : i32 { return dropped(); }\n";
        assert_eq!(e0769_count(body), 1);
    }

    /// Awaited on each branch that leaves, so no path out abandons it.
    #[test]
    fn test_lent_launch_awaited_on_every_path_is_clean() {
        let body = "fn both(skip : bool) : i32 {\n\
                        let h : Holder = makeHolder(2);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        if (skip) {\n\
                            let mut n : Node = await f;\n\
                            return n.v;\n\
                        }\n\
                        let m : Node = await f;\n\
                        return m.v;\n\
                    }\n\
                    fn main() : i32 { return both(true) - 2; }\n";
        assert_eq!(e0769_count(body), 0);
    }

    /// Awaited before the frame exits, the task is done with `h` when the
    /// frame frees it.
    #[test]
    fn test_lent_launch_awaited_in_its_frame_is_clean() {
        let body = "fn here() : i32 {\n\
                        let h : Holder = makeHolder(3);\n\
                        let mut f : Future<Node> = spawn child(h);\n\
                        let mut n : Node = await f;\n\
                        return n.v;\n\
                    }\n\
                    fn main() : i32 { return here() - 3; }\n";
        assert_eq!(e0769_count(body), 0);
    }
}
