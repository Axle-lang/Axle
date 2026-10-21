//! The per-function scope stacks and the frames they hold: loops, `try` scopes,
//! `finally` bodies, cleanups, caught-exception owners — and, beside each open
//! `try`, the exit releases its raising sites registered.
//!
//! Empty on entry and exit of every function; [`ScopeStacks::assert_clean`] holds
//! that, and every pop goes through a typed door that names the stack it
//! underflowed.

use std::num::NonZeroU32;

use axle_codegen_kernel::ir::{Addr, Block, Int, Pointer};

use super::emit_state::{CaughtExceptionOwner, Cleanup, LoopContext};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::lifetime::LifetimeSlot;

/// Per-`try {…}` scope state kept on `EmitState` while
/// the try body is being lowered. The `throw` lowerer reads the
/// stack to decide whether to short-circuit into a dispatch BB or
/// fall back to the abort-via-runtime path. Popped by [`ScopeStacks::close_try`],
/// which `emit_try_body_with_scope` calls once the try body is lowered. The
/// dispatch mechanism itself is documented in `exceptions/`.
///
/// [`Self::cleanup_depth`], [`Self::finally_depth`] and
/// [`Self::caught_exception_depth`] are floors of the same kind, taken as the
/// scope is pushed: a throw routed *to* this scope runs the frames registered
/// strictly above them, so the constructs it is entering keep their own frames
/// for their own exit.
#[derive(Clone, Copy)]
pub(crate) struct TryScope<'ctx> {
    /// `i8*` slot holding the thrown exception's pointer payload —
    /// loaded by the catch handler to bind the catch variable.
    pub(crate) value_slot: Addr<'ctx>,
    /// `i32` slot holding the thrown exception's static
    /// `TypeId.0` — read by the dispatch chain to pick a handler.
    pub(crate) class_slot: Addr<'ctx>,
    /// `u32` slot naming which raising site's exit release the exception in the
    /// slots above owes if it leaves the frame — `0` when it owes none. Written
    /// by every route into this scope, read by the rethrow tail.
    pub(crate) exit_release_slot: Addr<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(crate) dispatch_bb: Block<'ctx>,
    /// Floor for `emit_cleanups_above_depth`: a `synchronized` block englobing
    /// the try fires its unlock at its own exit, not at every routed throw.
    pub(crate) cleanup_depth: usize,
    /// Floor for `emit_finallies_above_depth`, taken *after* this construct's
    /// own `finally` frame, if any: a throw escaping a catch body runs the
    /// `finally` bodies of the constructs being abandoned, not this one's.
    pub(crate) finally_depth: usize,
    /// Floor for `emit_caught_exception_frees_above_depth`: a throw routed to
    /// this scope abandons the catch handlers pushed *inside* its try body, so
    /// it releases their caught objects; an enclosing handler's object sits at
    /// or below this depth and keeps its owner for its own later exit.
    pub(crate) caught_exception_depth: usize,
}

/// An exception in flight, as the SSA values that travel together: what was
/// thrown, its class, and the selector naming the exit release it owes.
///
/// The selector is a field so that no route into a scope can hand over an
/// exception without saying what it owes, and leave the slot holding the
/// previous exception's selector.
#[derive(Clone, Copy)]
pub(crate) struct PendingException<'ctx> {
    /// The thrown exception object, the value stored in [`TryScope::value_slot`].
    pub(crate) object: Pointer<'ctx>,
    /// The thrown class's `TypeId`, the value stored in [`TryScope::class_slot`].
    pub(crate) class_id: Int<'ctx>,
    /// A site's own [`ExitReleaseId`], `0` when it owes none, and the value read
    /// from the inner scope when the exception is passing through.
    pub(crate) exit_release: Int<'ctx>,
}

impl<'ctx> TryScope<'ctx> {
    /// Persist `exception` into this scope's allocas and branch to its dispatch
    /// BB. The canonical "route this throw into the matching catch" sequence —
    /// used by direct in-scope `throw`, by the post-call polling unwind path, and
    /// by the rethrow tail when an outer try-scope is on the stack.
    pub(in crate::hir_codegen) fn receive<'hir>(
        &self,
        cg: &ProgramCodegen<'ctx, 'hir>,
        exception: PendingException<'ctx>,
    ) -> Result<(), CodegenError> {
        cg.ir().store_at(self.value_slot, exception.object)?;
        cg.ir().store_at(self.class_slot, exception.class_id)?;
        cg.ir()
            .store_at(self.exit_release_slot, exception.exit_release)?;
        cg.ir().br(self.dispatch_bb)?;
        Ok(())
    }
}

/// Names one registered [`ExitRelease`] within a function. Never `0`, which means
/// "owes nothing" — the type says so, so no id can be mistaken for that selector.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ExitReleaseId(NonZeroU32);

impl ExitReleaseId {
    /// The id registered after `last`, the first when none has been. `None` once
    /// the ids of a function are exhausted.
    fn after(last: Option<Self>) -> Option<Self> {
        match last {
            None => Some(Self(NonZeroU32::MIN)),
            Some(Self(previous)) => previous.checked_add(1).map(Self),
        }
    }

    /// The value the selector slot holds for an exception owing this release.
    pub(crate) fn selector(self) -> u32 {
        self.0.get()
    }
}

/// One raising site's cleanups for the scopes below the `try` that receives its
/// exception, kept until the exception either is handled or leaves the frame.
///
/// Registered when the site routes into a `try` scope and replayed — after every
/// `finally` the exception crosses — by the rethrow tail that has no scope left
/// to hand the exception to.
#[derive(Clone)]
pub(crate) struct ExitRelease {
    /// The selector value that names this site.
    pub(crate) id: ExitReleaseId,
    /// The statements the site owes, in the order they run. Cloned out of the HIR
    /// because `EmitState` holds only `'ctx` data and cannot borrow a `'hir`
    /// statement.
    pub(crate) cleanups: Vec<axle_hir::HirStmt>,
}

/// Per-function scope stacks. Reset between functions by
/// `ProgramCodegen::reset_per_function_state`. The `assert_clean` invariant
/// catches stack leaks across function boundaries — every push must have a
/// matching pop, and `emit_body` exits with every stack empty.
///
/// The opposite imbalance — a pop with no matching push, a scope removed one
/// time too many — has no `assert_clean` to catch it: it surfaces on the pop
/// itself. Every pop therefore goes through a typed door (`pop_loop`,
/// `close_try`, `pop_finally`, `pop_cleanup`, `pop_caught_exception_owner`)
/// that names the stack in an `Internal` error rather than returning the bare
/// `Vec::pop`'s silent `None` — a missing frame otherwise reads downstream as a
/// fact that was never established, never as a fault.
#[derive(Default)]
pub(crate) struct ScopeStacks<'ctx> {
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// Stack of `try { ... } catch { ... }` scopes the builder is
    /// currently lowering inside. Pushed by [`Self::open_try`], popped by
    /// [`Self::close_try`], read through [`Self::innermost_try`].
    try_catch_stack: Vec<TryScope<'ctx>>,
    /// Stack of `finally { ... }` bodies for the try-constructs the
    /// builder is currently lowering inside. Cloned from the HIR —
    /// `EmitState` is `'ctx`-only, so it cannot hold an `&'hir HirBlock`.
    /// Consulted by every abrupt exit (`return` / `break` / `continue`
    /// / `throw` out of a catch body) via `emit_finallies_above_depth`
    /// so the `finally` runs on that path. The frame is pushed and popped by
    /// `exceptions::finally::ActiveFinally`, which pops it before the
    /// normal-completion and rethrow paths lower the body — those two own a
    /// continuation of their own and never read this stack.
    pub(crate) finally_stack: Vec<axle_hir::HirBlock>,
    /// LLVM-side cleanup stack ran on `return` / `throw`.
    pub(crate) cleanup_stack: Vec<Vec<Cleanup<'ctx>>>,
    /// Caught-exception objects owned by the `catch` handlers the builder is
    /// currently lowering inside, innermost last. Swept on the exits that
    /// abandon a handler without passing its object on — the clean exits
    /// (`return`, tail expression, `break`, `continue`), and the throw edges,
    /// each against a floor so a `try` nested inside a handler does not release
    /// the enclosing handler's object. See [`CaughtExceptionOwner`] and
    /// [`TryScope::caught_exception_depth`]. Pushed and popped by
    /// `exceptions::dispatch::emit_catch_handlers`.
    pub(crate) caught_exception_owners: Vec<CaughtExceptionOwner<'ctx>>,
    /// Allocas of locals sema flagged `owns_ffi_string`. Codegen
    /// emits `axle_string_free` against each at every function-exit
    /// path so the libc buffer behind the `AxleString` is released.
    /// Kept outside `cleanup_stack` so the scope-nesting depth math
    /// used by try-scope dispatch (`emit_cleanups_above_depth`) isn't
    /// perturbed — these are function-scoped, not block-scoped.
    pub(crate) owned_ffi_strings: Vec<Addr<'ctx>>,
    /// Stack-alloca slots registered for `@llvm.lifetime.{start,end}`
    /// emission. Pushed by every entry alloca; drained on clean
    /// function exit. Lives here (rather than alongside `locals` in
    /// `BindingState`) so [`Self::assert_clean`] catches the leak
    /// of an undrained slot the same way it catches a leaked
    /// `cleanup_stack` frame.
    pub(crate) lifetime_slots: Vec<LifetimeSlot<'ctx>>,
    /// The exit releases registered by the raising sites routed into each open
    /// `try` body, innermost last — pushed and popped with
    /// [`Self::try_catch_stack`], so the two have the same depth.
    exit_releases: Vec<Vec<ExitRelease>>,
    /// The last [`ExitReleaseId`] handed out, so ids are unique within a function.
    last_exit_release: Option<ExitReleaseId>,
}

impl<'ctx> ScopeStacks<'ctx> {
    /// Open the exit-release frame of a `try` scope the caller is pushing.
    pub(in crate::hir_codegen) fn open_try(&mut self, scope: TryScope<'ctx>) {
        self.try_catch_stack.push(scope);
        self.exit_releases.push(Vec::new());
    }

    /// Close the innermost `try` scope and hand back the exit releases its sites
    /// registered, which its rethrow tail needs once the exception finds no
    /// handler.
    pub(in crate::hir_codegen) fn close_try(&mut self) -> Result<Vec<ExitRelease>, CodegenError> {
        pop_or_underflow(&mut self.try_catch_stack, "try_catch_stack", "try body")?;
        pop_or_underflow(&mut self.exit_releases, "exit_releases", "try body")
    }

    /// The innermost open `try` scope, `None` outside every `try`.
    pub(in crate::hir_codegen) fn innermost_try(&self) -> Option<TryScope<'ctx>> {
        self.try_catch_stack.last().copied()
    }

    /// `true` when a `try` scope is open.
    pub(in crate::hir_codegen) fn has_open_try(&self) -> bool {
        !self.try_catch_stack.is_empty()
    }

    /// Register `cleanups` as what the site now routing into the innermost `try`
    /// scope owes if its exception leaves the frame; `None` when it owes nothing.
    pub(in crate::hir_codegen) fn register_exit_release(
        &mut self,
        cleanups: &[axle_hir::HirStmt],
    ) -> Result<Option<ExitReleaseId>, CodegenError> {
        if cleanups.is_empty() {
            return Ok(None);
        }
        let id = ExitReleaseId::after(self.last_exit_release)
            .ok_or_else(|| internal_err(msg::EXIT_RELEASE_IDS_EXHAUSTED))?;
        let releases = self.innermost_exit_releases()?;
        releases.push(ExitRelease {
            id,
            cleanups: cleanups.to_vec(),
        });
        self.last_exit_release = Some(id);
        Ok(Some(id))
    }

    /// Hand the exit releases of a closed `try` to the enclosing one: the
    /// exception they belong to now sits in its slots.
    pub(in crate::hir_codegen) fn adopt_exit_releases(
        &mut self,
        releases: Vec<ExitRelease>,
    ) -> Result<(), CodegenError> {
        self.innermost_exit_releases()?.extend(releases);
        Ok(())
    }

    fn innermost_exit_releases(&mut self) -> Result<&mut Vec<ExitRelease>, CodegenError> {
        self.exit_releases
            .last_mut()
            .ok_or_else(|| internal_err(msg::EXIT_RELEASE_STACK_OUT_OF_STEP))
    }

    /// Assert that no stack still holds frames between function bodies.
    /// Called by `ProgramCodegen::assert_per_function_state_clean` so the
    /// "no leaked frames between fns" invariant lives next to the stacks
    /// themselves.
    ///
    /// Live in release (CONV-027's discipline for the id tables): a leaked
    /// frame is a wrong break target or a wrong unwind for the *next* body, a
    /// miscompile with no diagnostic, so the check may not be a debug
    /// convenience.
    pub(in crate::hir_codegen) fn assert_clean(&self) {
        // Destructured with no `..`: a stack added to `ScopeStacks` fails to
        // compile until given a verdict, the exhaustiveness the HIR dispatch
        // relies on. Binding a field to `_` *is* that verdict.
        let Self {
            loop_stack,
            try_catch_stack,
            finally_stack,
            cleanup_stack,
            caught_exception_owners,
            // Function-scoped, not block-scoped: a body with several `return`
            // sites populates it and leaves it populated through `emit_body`,
            // so the between-functions reset clears it, not this check.
            owned_ffi_strings: _,
            // Only `@llvm.lifetime.end` needs these, and a body ending in a
            // `throw` legitimately leaves them undrained — best-effort metadata.
            lifetime_slots: _,
            exit_releases,
            // A counter, not a frame: it ends the function wherever it stopped.
            last_exit_release: _,
        } = self;
        assert!(
            loop_stack.is_empty(),
            "loop_stack leaked across functions: {} frame(s) still pending",
            loop_stack.len(),
        );
        assert!(
            try_catch_stack.is_empty(),
            "try_catch_stack leaked across functions: {} scope(s) still pending",
            try_catch_stack.len(),
        );
        assert!(
            finally_stack.is_empty(),
            "finally_stack leaked across functions: {} frame(s) still pending",
            finally_stack.len(),
        );
        assert!(
            cleanup_stack.is_empty(),
            "cleanup_stack leaked across functions: {} frame(s) still pending",
            cleanup_stack.len(),
        );
        assert!(
            exit_releases.is_empty(),
            "exit_releases leaked across functions: {} list(s) still pending",
            exit_releases.len(),
        );
        assert!(
            caught_exception_owners.is_empty(),
            "caught_exception_owners leaked across functions: {} owner(s) still \
             pending",
            caught_exception_owners.len(),
        );
    }

    /// Pop the innermost loop context. Pushed by
    /// `ProgramCodegen::push_loop_context`, closed by both loop engines after
    /// the body is lowered (`emit_body_and_latch`, `emit_range_body`).
    pub(in crate::hir_codegen) fn pop_loop(&mut self) -> Result<LoopContext<'ctx>, CodegenError> {
        pop_or_underflow(&mut self.loop_stack, "loop_stack", "loop body")
    }

    /// Pop the innermost `finally` frame. Pushed by `ActiveFinally::push` and
    /// closed by `ActiveFinally::pop`, the two halves of one type-state pair.
    pub(in crate::hir_codegen) fn pop_finally(
        &mut self,
    ) -> Result<axle_hir::HirBlock, CodegenError> {
        pop_or_underflow(&mut self.finally_stack, "finally_stack", "finally block")
    }

    /// Pop the innermost cleanup frame. Pushed and closed by
    /// `lower_synchronized`, which owns both sides of the pair.
    pub(in crate::hir_codegen) fn pop_cleanup(
        &mut self,
    ) -> Result<Vec<Cleanup<'ctx>>, CodegenError> {
        pop_or_underflow(
            &mut self.cleanup_stack,
            "cleanup_stack",
            "synchronized block",
        )
    }

    /// Pop the innermost caught-exception owner. Pushed and closed by
    /// `emit_catch_handlers`, which owns both sides of the pair.
    pub(in crate::hir_codegen) fn pop_caught_exception_owner(
        &mut self,
    ) -> Result<CaughtExceptionOwner<'ctx>, CodegenError> {
        pop_or_underflow(
            &mut self.caught_exception_owners,
            "caught_exception_owners",
            "catch handler",
        )
    }
}

/// The single door every scope-stack pop goes through: a pop that finds no
/// frame is a scope removed one time too many — an internal fault the caller
/// must surface, not the silent `None` a bare `Vec::pop` returns. `stack` names
/// the `ScopeStacks` field and `context` the lowering that closed it, so the
/// diagnostic says both which stack and where.
fn pop_or_underflow<T>(frames: &mut Vec<T>, stack: &str, context: &str) -> Result<T, CodegenError> {
    frames
        .pop()
        .ok_or_else(|| internal_err(msg::scope_stack_underflow(stack, context)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirStmt, HirStmtKind};

    use super::{internal_err, msg, ExitReleaseId, ScopeStacks};

    /// The nominal path of a typed pop door: a frame that was pushed comes back.
    /// `finally_stack` carries a plain `HirBlock`, so the door is exercised
    /// without an LLVM context.
    #[test]
    fn test_pop_finally_returns_the_pushed_frame() {
        let mut stacks = ScopeStacks::default();
        stacks.finally_stack.push(HirBlock::empty(Span::dummy()));
        let popped = stacks
            .pop_finally()
            .expect("a pushed finally frame must pop");
        assert!(popped.stmts.is_empty());
    }

    /// The error path the entry exists for: a pop with no frame names the stack
    /// it underflowed. Every door is asked on an empty stack, and the message —
    /// not merely the failure — is what is asserted (CONV-033).
    #[test]
    fn test_pop_scope_stack_on_empty_reports_named_underflow() {
        let mut stacks = ScopeStacks::default();
        let empty = [
            ("loop_stack", stacks.pop_loop().err()),
            ("try_catch_stack", stacks.close_try().err()),
            ("finally_stack", stacks.pop_finally().err()),
            ("cleanup_stack", stacks.pop_cleanup().err()),
            (
                "caught_exception_owners",
                stacks.pop_caught_exception_owner().err(),
            ),
        ];
        for (stack, err) in empty {
            let err = err.unwrap_or_else(|| panic!("popping `{stack}` on an empty stack"));
            assert!(
                err.to_string().contains(stack),
                "the error must name the `{stack}` it underflowed; got: {err}"
            );
        }
    }

    fn cleanup() -> Vec<HirStmt> {
        vec![HirStmt::new(HirStmtKind::Break, Span::dummy())]
    }

    /// With no `try` open there is no frame to register into: the stacks being
    /// out of step is reported, not read as "owes nothing".
    #[test]
    fn test_register_exit_release_without_an_open_try_is_reported() {
        let mut stacks = ScopeStacks::default();
        assert!(stacks.register_exit_release(&cleanup()).is_err());
    }

    /// Handing a closed `try`'s releases to an enclosing one that is not open
    /// reports the stacks being out of step rather than dropping the releases.
    #[test]
    fn test_adopt_exit_releases_without_an_open_frame_is_reported() {
        let mut stacks = ScopeStacks::default();
        let err = stacks
            .adopt_exit_releases(Vec::new())
            .expect_err("no frame is open to adopt into");
        assert_eq!(
            err.to_string(),
            internal_err(msg::EXIT_RELEASE_STACK_OUT_OF_STEP).to_string()
        );
    }

    /// A site that owes nothing registers nothing and takes no id.
    #[test]
    fn test_register_exit_release_of_nothing_registers_nothing() {
        let mut stacks = ScopeStacks::default();
        assert_eq!(stacks.register_exit_release(&[]).ok(), Some(None));
    }

    /// Two registrations in one function get distinct ids, the first being `1`
    /// — `0` is the selector of an exception that owes nothing.
    #[test]
    fn test_register_exit_release_numbers_sites_from_one() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        let first = stacks.register_exit_release(&cleanup()).ok().flatten();
        let second = stacks.register_exit_release(&cleanup()).ok().flatten();
        assert_eq!(first.map(ExitReleaseId::selector), Some(1));
        assert_eq!(second.map(ExitReleaseId::selector), Some(2));
    }

    /// The site registered is the one the innermost `try` replays: it lands in
    /// that frame's list, in registration order.
    #[test]
    fn test_register_exit_release_lists_sites_in_the_innermost_frame() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        stacks.exit_releases.push(Vec::new());
        let id = stacks.register_exit_release(&cleanup()).ok().flatten();
        let innermost = stacks.innermost_exit_releases().expect("a frame is open");
        assert_eq!(innermost.len(), 1);
        assert_eq!(Some(innermost[0].id), id);
        stacks.exit_releases.pop();
        assert!(
            stacks
                .innermost_exit_releases()
                .expect("a frame is open")
                .is_empty(),
            "the enclosing frame registered nothing"
        );
    }

    /// Ids run out before they wrap onto `0`: the exhaustion is reported rather
    /// than reusing a selector that names no site.
    #[test]
    fn test_register_exit_release_past_the_last_id_is_reported() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        stacks.last_exit_release = Some(ExitReleaseId(NonZeroU32::MAX));
        assert!(stacks.register_exit_release(&cleanup()).is_err());
    }
}
