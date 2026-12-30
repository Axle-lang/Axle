//! The frame-escape descent — one arm per HIR variant.
//!
//! The enumeration is exhaustive on purpose: a new `HirStmtKind` or
//! `HirExprKind` breaks the build here and forces a decision on whether it can
//! carry an arena pointer into an escaping position.

use std::mem;

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirArraySegment, HirCallExpr, HirExpr, HirExprKind, HirSpawn};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::route::EscapeRoute;
use super::walker::FrameWalker;

impl FrameWalker<'_> {
    /// Frame-escape only the args the callee keeps: `own` params, args it moves
    /// into a container it owns, function values it may store. An unknown or
    /// machine target keeps everything — under-marking reads the reset arena,
    /// over-marking costs a tier. The stack-escape pass reads the same holders,
    /// but leaves with its frame an argument an awaited call does not take
    /// over; here that argument stays off the arena, which only costs the tier.
    fn mark_retained_call_args(&mut self, call: &HirCallExpr) {
        for (i, arg) in call.args.iter().enumerate() {
            if self.facts.holders_of(&call.target, i).any()
                || matches!(arg.ty, HirType::Function(_))
            {
                self.mark_frame(arg, EscapeRoute::KeptByTheCallee);
            }
        }
    }

    /// Open the container scope of an allocation and route its constructor
    /// arguments; the caller descends and closes the scope.
    ///
    /// A constructor that parks the object it builds hands its address to a
    /// holder that outlives this frame, and the rewind at the frame's exit would
    /// leave the holder naming recycled storage: the allocation is a frame
    /// escape, as it is for the stack pass.
    fn enter_allocation(&mut self, alloc: &HirExpr) {
        if self.facts.allocation_may_park_receiver(alloc) {
            self.mark_frame(alloc, EscapeRoute::ParkedByItsConstructor);
        }
        self.alloc_stack.push(alloc.id);
        for arg in self.facts.allocation_ctor_args(alloc) {
            self.place_ctor_arg(alloc.id, arg);
        }
    }

    /// The spawned expression and each launch argument cross the thread
    /// boundary: an arena is per-frame, so another thread would read it after
    /// the frame resets. Mirror of the stack pass, which marks the same set.
    fn mark_launch_operands(&mut self, spawn: &HirSpawn) {
        self.mark_frame(&spawn.call, EscapeRoute::CrossesToAnotherTask);
        for arg in spawn.launch_args() {
            self.mark_frame(arg, EscapeRoute::CrossesToAnotherTask);
        }
    }
}

impl HirVisit for FrameWalker<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        // Only the function body's tail is an implicit return; consuming the
        // `is_fn_body_tail` bit here spares every nested block. A nested tail
        // that flows out is peeled by the enclosing `mark_frame` `Block` arm,
        // so `let x = { …; new T() }` arena-promotes when `x` does not escape.
        if mem::replace(&mut self.is_fn_body_tail, false) {
            if let Some(tail) = &block.result {
                self.mark_frame(tail, EscapeRoute::Returned);
            }
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) => self.mark_frame(e, EscapeRoute::Returned),
            HirStmtKind::Throw(t) => self.mark_frame(&t.value, EscapeRoute::Thrown),
            HirStmtKind::SuperCall(call) => {
                for arg in self.facts.constructor_args(call.base_ctor, &call.args) {
                    if arg.retains() || matches!(arg.value.ty, HirType::Function(_)) {
                        self.mark_frame(arg.value, EscapeRoute::HandedToBaseConstructor);
                    }
                }
            }
            // The allocator is handed the operand's address; an arena bump
            // pointer is not one it can take back.
            HirStmtKind::Free(operand) => self.mark_frame(operand, EscapeRoute::ReleasedByHand),
            // No frame-escape decision at this statement: the expressions they
            // hold are classified by `visit_expr` as the descent reaches them.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(None)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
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
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Each branch of a conditional-by-value form may flow anywhere the
        // parent expects, so every branch is marked; the classifier is shared
        // with the stack pass, so the two never diverge.
        if let Some(cf) = expr.as_control_flow() {
            cf.for_each_branch(|b| self.mark_frame(b, EscapeRoute::BranchOfAConditionalValue));
        }
        match &expr.kind {
            HirExprKind::Call(c) => self.mark_retained_call_args(c),
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => {
                self.enter_allocation(expr);
                walk_hir_expr(self, expr);
                self.alloc_stack.pop();
                return;
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.place_child(&f.value);
                }
            }
            // An enum payload is stored by pointer and freed by the enum's
            // synthesised teardown (`libc::free`), never an arena reset, so a
            // returned / stored enum must not carry an arena pointer.
            HirExprKind::EnumCtor { payload: xs, .. }
            | HirExprKind::ArrayInit(xs)
            | HirExprKind::TupleInit(xs)
            | HirExprKind::HeapArrayInit { elements: xs, .. } => {
                for x in xs {
                    self.place_child(x);
                }
            }
            HirExprKind::ArrayConcat { segments, .. } => {
                for seg in segments {
                    let (HirArraySegment::One(e) | HirArraySegment::Spread(e)) = seg;
                    self.place_child(e);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => self.place_child(value),
            HirExprKind::Assign(a) => self.handle_assign(&a.target, &a.value),
            HirExprKind::Compound(c) => self.handle_assign(&c.target, &c.value),
            HirExprKind::Spawn(spawn) => self.mark_launch_operands(spawn),
            // Refcount ops imply shared ownership across frames, so the operand
            // stays heap-resident. `share x` frees the operand's
            // buffer with libc `free`, which an arena pointer cannot undergo.
            HirExprKind::RefcountInc { inner, .. }
            | HirExprKind::RefcountDec { inner, .. }
            | HirExprKind::ShareOwned(inner) => self.mark_frame(inner, EscapeRoute::SharedOrCounted),
            // No per-node decision here: leaves and reads carry no allocation;
            // operators and casts flow operands through `walk_hir_expr`; the
            // conditional-value forms were marked by the `as_control_flow`
            // classifier above.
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
            | HirExprKind::ArrayLen(_)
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
            | HirExprKind::AddrOf(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            // A capture is a by-value scalar or a `Shared<T>` handle — sema
            // refuses any other (E0731) — so it names no arena storage; the
            // environment itself is stack/heap-managed, never arena.
            // `EnvCapture` only appears in a hoisted body.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}
