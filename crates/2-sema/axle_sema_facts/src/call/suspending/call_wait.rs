//! What one site of a plain body does with a wait, read the way a state
//! machine would cut it: nothing, an `await` of the callee's machine, an
//! `await` of a parking native's twin, or a wait no `await` can stand in for.
//!
//! The one classification the frame form and the machine clone share. The
//! frame form reads it to decide that a body can be cut; the clone reads it to
//! cut the body. A site the two read differently would be a machine with a
//! native frame under its resume.
//!
//! Entry: a site of a body, and the suspension fact. Exit: its answer; the
//! program is unchanged.

use axle_common::abi::suspend_form::{self, NativeWait, SuspendForm};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{HirFunctionKind, UnawaitableCall};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::call::from_hir::TraitPolicy;

use super::{FrameReach, SuspendingFrames};

/// What a site does with a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallWait {
    /// Nothing the site reaches waits on this frame.
    None,
    /// The site calls this function by name, and its frame waits: a machine awaits
    /// the callee's own machine in its place.
    Machine(FunctionId),
    /// The site calls a parking native: a machine awaits this twin, with the
    /// same arguments.
    Twin(FunctionId),
    /// The site calls this body, which keeps a stack of its own; its caller
    /// keeps one too.
    NeedsAStack(FunctionId),
    /// The site reaches a wait through a call no `await` can stand in for.
    Unawaitable(UnawaitableCall),
}

impl CallWait {
    /// Whether a machine turns the site into an `await`.
    pub fn is_awaitable(self) -> bool {
        match self {
            CallWait::Machine(_) | CallWait::Twin(_) => true,
            CallWait::None | CallWait::NeedsAStack(_) | CallWait::Unawaitable(_) => false,
        }
    }
}

impl SuspendingFrames {
    /// What the expression `expr` does with a wait, on the frame it runs on.
    ///
    /// A call is read through [`frame_reach`](Self::frame_reach), the graph's
    /// own reading; an allocation runs a constructor and a `Shared<T>` release
    /// may run a destructor, so a wait behind either has no `await` to become.
    pub fn call_wait(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        expr: &HirExpr,
    ) -> CallWait {
        if let HirExprKind::Call(call) = &expr.kind {
            return match self.frame_reach(program, traits, call) {
                FrameReach::Suspends => self.waiting_call(program, call),
                FrameReach::Clean
                | FrameReach::UnnameableTarget
                | FrameReach::UnnameableFrame(_) => CallWait::None,
            };
        }
        let behind = |reach: FrameReach, call: UnawaitableCall| match reach {
            FrameReach::Suspends => Some(CallWait::Unawaitable(call)),
            FrameReach::Clean | FrameReach::UnnameableTarget | FrameReach::UnnameableFrame(_) => {
                None
            }
        };
        behind(
            self.allocation_frame_reach(program, expr),
            UnawaitableCall::Constructor,
        )
        .or_else(|| {
            behind(
                self.expression_cleanup_reach(program, expr),
                UnawaitableCall::Teardown,
            )
        })
        .unwrap_or(CallWait::None)
    }

    /// What the teardown statement `stmt` does with a wait: a destructor that
    /// waits has no `await` to become.
    pub fn statement_wait(&self, program: &HirProgram, stmt: &HirStmt) -> CallWait {
        match self.statement_cleanup_reach(program, stmt) {
            FrameReach::Suspends => CallWait::Unawaitable(UnawaitableCall::Teardown),
            FrameReach::Clean | FrameReach::UnnameableTarget | FrameReach::UnnameableFrame(_) => {
                CallWait::None
            }
        }
    }

    /// The first site of `body` that reaches a wait no `await` can stand in
    /// for, in walk order. A `spawn`'s own call runs on the task's frame and is
    /// skipped; its arguments are not.
    pub fn first_unawaitable_call(
        &self,
        program: &HirProgram,
        traits: TraitPolicy<'_>,
        body: &HirBlock,
    ) -> Option<UnawaitableCall> {
        let mut walk = UnawaitableWalk {
            frames: self,
            program,
            traits,
            found: None,
        };
        walk_hir_block(&mut walk, body);
        walk.found
    }

    /// A call that reaches a wait: which one a machine can await.
    ///
    /// A body that [`owns_a_machine`] is awaited; a native is awaited through
    /// its twin, or keeps its caller on a stack.
    fn waiting_call(&self, program: &HirProgram, call: &HirCallExpr) -> CallWait {
        let callee = program
            .resolve_call_fid(&call.target)
            .and_then(|fid| program.try_function(fid));
        match (&call.target, callee) {
            (HirCallTarget::Function(_) | HirCallTarget::Method { .. }, Some(f)) if f.is_native => {
                match twin_of(program, f) {
                    Some(twin) => CallWait::Twin(twin),
                    None => CallWait::NeedsAStack(f.id),
                }
            }
            (_, Some(f)) if self.needs_stack.contains_key(&f.id) => CallWait::NeedsAStack(f.id),
            (HirCallTarget::Function(_) | HirCallTarget::Method { .. }, Some(f))
                if owns_a_machine(program, f) =>
            {
                CallWait::Machine(f.id)
            }
            (HirCallTarget::Method { .. }, _) => CallWait::Unawaitable(UnawaitableCall::Method),
            (HirCallTarget::Constructor(_), _) => {
                CallWait::Unawaitable(UnawaitableCall::Constructor)
            }
            (HirCallTarget::TraitMethod { .. }, _) => {
                CallWait::Unawaitable(UnawaitableCall::TraitSlot)
            }
            (
                HirCallTarget::Function(_)
                | HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_),
                _,
            ) => CallWait::Unawaitable(UnawaitableCall::UnresolvedBody),
        }
    }
}

/// Whether a call can name a machine cut out of `f`: a free function, a static
/// method, or a method of a class.
///
/// A value type's method takes the address of a value the calling frame holds,
/// which does not survive the segment that took it. An allocation runs a
/// constructor and a scope exit a destructor, so neither has a call to await.
pub fn owns_a_machine(program: &HirProgram, f: &HirFunction) -> bool {
    match f.kind {
        HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => true,
        HirFunctionKind::Method { class, .. } => {
            matches!(program.type_def(class), HirTypeDef::Class { .. })
        }
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => false,
    }
}

/// The twin a machine awaits in place of the parking native `f`, when the
/// suspend-form table names one and this program carries it: a twin the
/// program did not import is no door, and the native keeps its caller's stack.
pub fn twin_of(program: &HirProgram, f: &HirFunction) -> Option<FunctionId> {
    match suspend_form::native_wait(&f.name)? {
        NativeWait::Form(SuspendForm::AwaitTwin(twin)) => program.native_named(twin),
        NativeWait::Lacks(_) => None,
    }
}

struct UnawaitableWalk<'a> {
    frames: &'a SuspendingFrames,
    program: &'a HirProgram,
    traits: TraitPolicy<'a>,
    found: Option<UnawaitableCall>,
}

impl UnawaitableWalk<'_> {
    fn note(&mut self, wait: CallWait) {
        if let (None, CallWait::Unawaitable(call)) = (self.found, wait) {
            self.found = Some(call);
        }
    }
}

impl HirVisit for UnawaitableWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.note(self.frames.statement_wait(self.program, stmt));
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            for arg in spawn.launch_args() {
                self.visit_expr(arg);
            }
            return;
        }
        self.note(self.frames.call_wait(self.program, self.traits, expr));
        walk_hir_expr(self, expr);
    }
}
