//! The `async fn` body walker — one `HirVisit` collecting every rule the
//! flat coroutine state machine cannot express, plus the handle-portability
//! gate that applies in any body.
//!
//! Entry: one user function, the program it belongs to, the shared
//! [`SuspendingFrames`] fact and the trait dispatch rows. Exit: the errors
//! it produced, pushed into the sink; the program is read-only throughout.
//!
//! The body-shape rules (E0721, E0722, E0723, E0725, E0726, E0767) fire **only
//! in an `async` body** — the same shape is legal in an ordinary function, the
//! stackful-task body `spawn` runs. E0729 fires in any body, on a result
//! with no handle transport and on a launch operand holding a `Future<T>`.
//!
//! E0767 also reads the teardown `drop_insertion` leaves in the body — a
//! stack or owned object's destructor, a handle's release, a `Shared<T>`
//! decrement — as a call on this frame, since it runs the class destructor
//! there at a scope exit no source token marks.
//!
//! A `spawn`'s target is exempt **positionally**, whatever its shape: it runs
//! on the task's frame. Its arguments are calls this body makes, and stay gated.
//! Every arm list is enumerated rather than `_`, so a new loop, cleanup scope,
//! suspension or arena form breaks the build instead of reaching an async body
//! ungated.

use axle_common::abi::fn_name::MAIN;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::{AWAIT_KEYWORD, TIMEOUT_METHOD};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{SpawnResult, SuspensionKind};

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirSpawn};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending::{FrameReach, SuspendingFrames};
use axle_sema_facts::call::trait_rows::TraitRows;

use axle_hir::pretty;

use super::async_callee_name::{callee_display_name, function_display_name};
use super::async_cleanup as cleanup;
use crate::error::msg::async_rules::ProtectedScope;
use crate::error::SemanticError;
use crate::hir_checks::concurrency::type_reach::TypeReach;

/// Walk one user function's body, pushing every rule it violates. `frames` is
/// `None` when the suspension graph could not be built: the caller has
/// reported that, and E0767 alone goes unasked.
pub(super) fn run(
    program: &HirProgram,
    errors: &mut Vec<SemanticError>,
    frames: Option<&SuspendingFrames>,
    rows: &TraitRows,
    f: &HirFunction,
) {
    let mut v = AsyncRules {
        program,
        errors,
        frames,
        rows,
        in_async_body: f.is_async,
        loop_depth: 0,
        protected: None,
        has_suspension: false,
        spawn_target_exempt: false,
    };
    if f.is_async && f.name == MAIN {
        v.errors.push(SemanticError::async_main(f.span));
    }
    walk_hir_block(&mut v, &f.body);
    // E0723 (async main) is the primary diagnosis for `async fn main`;
    // don't also fire E0726 (no suspension) on the same function.
    if f.is_async && f.name != MAIN && !v.has_suspension {
        v.errors.push(SemanticError::async_without_await(f.span));
    }
}

struct AsyncRules<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
    /// The program's suspending frames — what an async body may not reach
    /// by a direct call, transitively. `None` when they could not be derived.
    frames: Option<&'a SuspendingFrames>,
    /// The trait dispatch rows, keyed by trait: a trait call reaches the
    /// closed set of bodies they name.
    rows: &'a TraitRows,
    in_async_body: bool,
    loop_depth: u32,
    /// The innermost protected construct, when inside one.
    protected: Option<ProtectedScope>,
    /// Whether an async body suspended anywhere — E0726's verdict.
    has_suspension: bool,
    /// Raised by the `Spawn` arm, read and cleared by the target node's own
    /// visit one level down.
    spawn_target_exempt: bool,
}

impl HirVisit for AsyncRules<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // `synchronized`, the one such statement, parks the task driving this
        // machine while another holder owns the monitor.
        if self.in_async_body && stmt.suspension_point() == SuspensionKind::LeavesFrame {
            self.errors
                .push(SemanticError::async_synchronized_parks(stmt.span));
        }
        if self.in_async_body {
            if let Some(frames) = self.frames {
                cleanup::refuse_statement(self.program, frames, stmt, self.errors);
            }
        }
        match &stmt.kind {
            // E0721's loop is the whole statement, not the cycle `LoopParts`
            // describes: the segmenter keeps a loop statement in one arm, so an
            // await anywhere in it — the `for` init that runs once included —
            // has no state to resume into. The exhaustive walk covers every part.
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => {
                self.loop_depth += 1;
                walk_hir_stmt(self, stmt);
                self.loop_depth -= 1;
            }
            // Suspension-safe: each resume re-establishes the catch block. A
            // `finally` (or a resource's `close()`) would replay, so stays gated.
            HirStmtKind::TryCatch(tc) if tc.finally_block.is_none() => {
                walk_hir_stmt(self, stmt);
            }
            HirStmtKind::TryCatch(_) => self.scoped(ProtectedScope::TryFinally, stmt),
            HirStmtKind::Synchronized(_) => self.scoped(ProtectedScope::Synchronized, stmt),
            HirStmtKind::Defer(_) => self.scoped(ProtectedScope::Defer, stmt),
            // Only a constructor runs it, and no constructor is `async`; its own
            // arm, so an async constructor would meet it.
            HirStmtKind::SuperCall(_) => walk_hir_stmt(self, stmt),
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Consumed here, so the target's arguments are visited gated.
        let spawn_target = std::mem::replace(&mut self.spawn_target_exempt, false);
        let gated = self.in_async_body && !spawn_target;
        if gated && expr.suspension_point() == SuspensionKind::LeavesFrame {
            self.note_suspension(expr);
        }
        match &expr.kind {
            // Runs no user code; its address is reached by the descent.
            HirExprKind::Prefetch(_) => {}
            // The suspension is read off `suspension_point` above, the one
            // classification of what leaves the frame. The consumer narrows
            // the i64 handle back to the result type, so it gates the same
            // portable set as the launch, in any body.
            HirExprKind::Await(_) => self.check_consumed_portable(AWAIT_KEYWORD, expr),
            HirExprKind::AwaitTimeout(_) => self.check_consumed_portable(TIMEOUT_METHOD, expr),
            HirExprKind::ArenaAlloc(_) => {
                if gated {
                    self.errors
                        .push(SemanticError::async_arena_alloc(expr.span));
                }
            }
            HirExprKind::Call(call) => {
                if gated {
                    if let Some(frames) = self.frames {
                        self.check_call(frames, call);
                    }
                }
            }
            // `new T(args)` runs its constructor on this frame as a call
            // would. Not `ArenaAlloc`: E0725 already owns that site.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                if gated {
                    if let Some(class) = expr.allocation_ctor_type() {
                        self.check_allocation(class, expr);
                    }
                }
            }
            // Dropping the last reference runs the class destructor on this
            // frame, at a release site no source token marks.
            HirExprKind::RefcountDec { class_id, .. } => {
                if let (true, Some(frames), Some(class)) = (gated, self.frames, class_id) {
                    cleanup::refuse_release(self.program, frames, expr, *class, self.errors);
                }
            }
            HirExprKind::Spawn(inner) => {
                if gated {
                    self.spawn_target_exempt = true;
                }
                self.check_launch(inner, expr.span);
            }
            HirExprKind::IntLiteral(_)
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
            | HirExprKind::NewArray(_)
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
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The value a launch produces, and whether it crosses a handle slot on the
/// way to whoever receives it.
///
/// A handed result rides the launch's slot to its `await`. A discarded one (a
/// `Thread` entry's) crosses nothing — unless the entry is a coroutine, whose
/// machine widens its result into its own handle; then the handle's `T` is the
/// one gated. Reads the fate [`HirSpawn::launch`] seeds.
fn slot_crossing(spawn: &HirSpawn) -> (&HirType, bool) {
    let coroutine_result = if let HirType::Future(t) = &spawn.call.ty {
        Some(t.as_ref())
    } else {
        None
    };
    let result_ty = coroutine_result.unwrap_or(&spawn.call.ty);
    let crosses_slot = match spawn.result {
        SpawnResult::Handed => true,
        SpawnResult::Discarded(_) => coroutine_result.is_some(),
    };
    (result_ty, crosses_slot)
}

impl AsyncRules<'_> {
    /// Walk `stmt` with `protected` set to `ctx`, restoring the
    /// previous (outer) protected context afterwards.
    fn scoped(&mut self, ctx: ProtectedScope, stmt: &HirStmt) {
        let prev = self.protected;
        self.protected = Some(ctx);
        walk_hir_stmt(self, stmt);
        self.protected = prev;
    }

    /// Record a suspension of the machine — so E0726 does not fire — and
    /// refuse it where the flat loop+dispatch machine cannot resume: inside a
    /// structured loop, or inside a scope whose cleanup would replay at it.
    fn note_suspension(&mut self, expr: &HirExpr) {
        self.has_suspension = true;
        if self.loop_depth > 0 {
            self.errors
                .push(SemanticError::async_await_in_loop(expr.span));
        }
        if let Some(ctx) = self.protected {
            self.errors
                .push(SemanticError::async_await_in_protected(ctx, expr.span));
        }
    }

    /// Gate a launch, in any body: the value crossing its handle slot must be
    /// portable, and no operand may carry a handle into the task.
    fn check_launch(&mut self, launch: &HirSpawn, span: Span) {
        let (result_ty, crosses_slot) = slot_crossing(launch);
        if crosses_slot && !result_ty.is_handle_portable() {
            let found = pretty::pretty_type(&self.program.types, result_ty);
            self.errors.push(SemanticError::handle_type_not_portable(
                &launch.runtime.verb(),
                &found,
                span,
            ));
        }
        self.refuse_handles_handed_over(launch);
    }

    /// Gate a handle's consumer, spelled `verb` in the diagnostic: the value
    /// it narrows out of the handle's slot must be portable.
    fn check_consumed_portable(&mut self, verb: &str, consumer: &HirExpr) {
        if !consumer.ty.is_handle_portable() {
            let found = pretty::pretty_type(&self.program.types, &consumer.ty);
            self.errors.push(SemanticError::handle_type_not_portable(
                verb,
                &found,
                consumer.span,
            ));
        }
    }

    /// Refuse each launch operand that holds a `Future<T>` handle anywhere
    /// inside it — the handle itself, an array of them, or an object (a
    /// `Shared<T>` among them) with one in a field. The task may run on
    /// another carrier, whose table the handle is no key into.
    fn refuse_handles_handed_over(&mut self, launch: &HirSpawn) {
        for operand in launch.launch_args() {
            if TypeReach::over(self.program).holds_future_handle(&operand.ty) {
                let found = pretty::pretty_type(&self.program.types, &operand.ty);
                self.errors
                    .push(SemanticError::future_handle_crosses_launch(
                        &launch.runtime.verb(),
                        &found,
                        operand.span,
                    ));
            }
        }
    }

    /// Refuse a call in an `async fn` body whose callee's frame suspends, or
    /// holds a call the program cannot name.
    fn check_call(&mut self, frames: &SuspendingFrames, call: &HirCallExpr) {
        let span = call.callee_span;
        match frames.frame_reach(self.program, TraitPolicy::Expand(self.rows), call) {
            FrameReach::Clean => {}
            FrameReach::Suspends => {
                self.errors
                    .push(match callee_display_name(self.program, call) {
                        Some(name) => SemanticError::async_direct_call_to_suspending(name, span),
                        None => SemanticError::async_direct_call_to_unnamed_suspending(span),
                    });
            }
            // Undecidable, so refused.
            FrameReach::UnnameableTarget => self
                .errors
                .push(SemanticError::async_call_through_an_unnameable_target(span)),
            // The diagnostic names the callee, not the site behind it.
            FrameReach::UnnameableFrame(fid) => {
                self.errors
                    .push(match function_display_name(self.program, fid) {
                        Some(name) => {
                            SemanticError::async_call_to_a_frame_holding_an_unnameable_call(
                                name, span,
                            )
                        }
                        None => SemanticError::async_call_through_an_unnameable_target(span),
                    });
            }
        }
    }

    /// Refuse an allocation in an `async fn` body whose constructor's frame
    /// suspends, or holds a call the program cannot name.
    fn check_allocation(&mut self, class: TypeId, expr: &HirExpr) {
        let Some(frames) = self.frames else {
            return;
        };
        let name = self.program.type_def(class).name();
        match frames.allocation_frame_reach(self.program, expr) {
            FrameReach::Clean => {}
            FrameReach::Suspends => self
                .errors
                .push(SemanticError::async_constructor_suspends(name, expr.span)),
            // An allocation always names its class, so never this variant.
            FrameReach::UnnameableTarget => {}
            FrameReach::UnnameableFrame(_) => self.errors.push(
                SemanticError::async_call_to_a_frame_holding_an_unnameable_call(name, expr.span),
            ),
        }
    }
}
