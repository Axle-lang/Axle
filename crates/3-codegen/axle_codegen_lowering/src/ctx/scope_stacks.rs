//! The per-function scope stacks and the frames they hold: loops, `try` scopes,
//! cleanups, caught-exception owners — and, beside each open
//! `try`, the exit releases its raising sites registered.
//!
//! Empty on entry and exit of every function; [`ScopeStacks::assert_clean`] holds
//! that, and every pop goes through a typed door that names the stack it
//! underflowed.

use std::collections::VecDeque;
use std::num::NonZeroU32;

use axle_hir::expr::WithheldLevel;
use axle_hir::stmt::HirStmt;

use axle_codegen_kernel::unwinding::{Floor, Pending};
use axle_codegen_llvm_kernel::ir::{Addr, Block, Int, Pointer};

use super::emit_state::{CaughtExceptionOwner, Cleanup, LoopContext};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::optimization::lifetime::LifetimeSlot;

/// Per-`try {…}` state kept while the body is lowered, popped by
/// [`ScopeStacks::close_try`]. The `throw` lowerer reads the stack to choose
/// between branching into a dispatch block and aborting through the runtime;
/// the dispatch itself is documented in `exceptions/`.
///
/// [`Self::cleanup_depth`], [`Self::loop_depth`] and
/// [`Self::caught_exception_depth`] are floors taken as the scope is pushed: a
/// throw routed *to* this scope runs the frames registered strictly above them,
/// and the constructs it is entering keep their own for their own exit.
#[derive(Clone, Copy)]
pub(crate) struct TryScope<'ctx> {
    /// The thrown exception's pointer, loaded by the handler to bind the catch
    /// variable.
    pub(crate) value_slot: Addr<'ctx>,
    /// The thrown exception's static `TypeId.0`, read by the dispatch chain.
    pub(crate) class_slot: Addr<'ctx>,
    /// The raising site's exit release the exception owes if it leaves the frame,
    /// `0` for none. Written by every route into this scope, read by the
    /// rethrow tail.
    pub(crate) exit_release_slot: Addr<'ctx>,
    /// First block of the dispatch chain; a `throw` in the body branches here
    /// after writing the slots.
    pub(crate) dispatch_bb: Block<'ctx>,
    /// Floor for `emit_cleanups_above_depth`: an enclosing `synchronized` unlocks
    /// at its own exit, not at every routed throw.
    pub(crate) cleanup_depth: usize,
    /// How many loops were open around the `try`: a jump written outside it, on
    /// the way out of the body, targets one of those.
    pub(crate) loop_depth: usize,
    /// Floor for `emit_caught_exception_frees_above_depth`: a routed throw
    /// abandons the handlers pushed *inside* the body and releases their
    /// objects; an enclosing handler's sits at or below and keeps its owner.
    pub(crate) caught_exception_depth: usize,
}

/// An exception in flight, as the SSA values that travel together: what was
/// thrown, its class, and the selector naming the exit release it owes.
///
/// The selector is a field so no route can hand over an exception without
/// saying what it owes and leave the slot holding the previous one's.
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
    /// BB. The one sequence by which a throw, a post-call unwind or a rethrow
    /// enters a scope.
    pub(crate) fn receive<'hir>(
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
/// exception, kept until the exception is handled or has left the frame.
///
/// Registered when the site routes into a `try` scope. Each rethrow tail the
/// exception reaches takes the level of the `try` it is leaving
/// ([`Self::leave_try`]) and replays it after that `try`'s `finally`; what is
/// left travels with the exception to the enclosing scope.
#[derive(Clone)]
pub(crate) struct ExitRelease {
    /// The selector value that names this site.
    pub(crate) id: ExitReleaseId,
    /// What the site owes at each `try` its exception has still to leave, the
    /// innermost first. Cloned out of the HIR because `EmitState` holds only
    /// `'ctx` data and cannot borrow a `'hir` statement.
    levels: VecDeque<Vec<HirStmt>>,
}

impl ExitRelease {
    /// What the site owes at the `try` now being left, taken off the levels
    /// still to come. Nothing once every level has been taken.
    pub(crate) fn leave_try(&mut self) -> Vec<HirStmt> {
        self.levels.pop_front().unwrap_or_default()
    }
}

/// A `try` and what was entered inside it, off the stacks while an exit that
/// leaves it is lowered.
#[must_use = "the code after the exit is still inside the `try`: `step_back_into_try`"]
pub(crate) struct LeftTry<'ctx> {
    scope: TryScope<'ctx>,
    exit_releases: Vec<ExitRelease>,
    loops: Pending<LoopContext<'ctx>>,
    /// The locks taken in the body, which the exit releases.
    pub(crate) cleanups: Pending<Cleanup<'ctx>>,
    /// The objects of the handlers the exit abandons.
    pub(crate) caught_exceptions: Pending<CaughtExceptionOwner<'ctx>>,
}

/// Per-function scope stacks, reset by `ProgramCodegen::reset_per_function_state`.
/// Every push has a matching pop and `emit_body` exits with every stack empty,
/// which `assert_clean` checks.
///
/// A pop with no push has no such check: it surfaces on the pop itself. Every
/// pop goes through a typed door (`pop_loop`, `close_try`, `pop_cleanup`,
/// `pop_caught_exception_owner`) naming its stack in an
/// `Internal` error, since a bare `Vec::pop`'s `None` reads downstream as a
/// fact never established, not as a fault.
#[derive(Default)]
pub(crate) struct ScopeStacks<'ctx> {
    /// Loop contexts, for `break` / `continue`.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// The `try` scopes being lowered: [`Self::open_try`], [`Self::close_try`],
    /// [`Self::innermost_try`].
    try_catch_stack: Vec<TryScope<'ctx>>,
    /// Cleanups run on `return` / `throw`.
    pub(crate) cleanup_stack: Vec<Cleanup<'ctx>>,
    /// Caught-exception objects owned by the open `catch` handlers, innermost
    /// last. Swept on the exits that abandon a handler without passing its
    /// object on (clean exits and throw edges), each against a floor so a `try`
    /// nested in a handler spares the enclosing handler's object. See
    /// [`CaughtExceptionOwner`] and [`TryScope::caught_exception_depth`];
    /// `exceptions::dispatch::emit_catch_handlers` pushes and pops.
    pub(crate) caught_exception_owners: Vec<CaughtExceptionOwner<'ctx>>,
    /// Allocas of locals sema flagged `owns_ffi_string`, freed at every
    /// function exit. Apart from `cleanup_stack` so the depth math of try-scope
    /// dispatch (`emit_cleanups_above_depth`) is not perturbed: these are
    /// function-scoped, not block-scoped.
    pub(crate) owned_ffi_strings: Vec<Addr<'ctx>>,
    /// Entry allocas registered for `@llvm.lifetime.{start,end}`, drained on a
    /// clean function exit.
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
    pub(crate) fn open_try(&mut self, scope: TryScope<'ctx>) {
        self.try_catch_stack.push(scope);
        self.exit_releases.push(Vec::new());
    }

    /// Close the innermost `try` scope and hand back the exit releases its sites
    /// registered, which its rethrow tail needs once the exception finds no
    /// handler.
    pub(crate) fn close_try(&mut self) -> Result<Vec<ExitRelease>, CodegenError> {
        pop_or_underflow(&mut self.try_catch_stack, "try_catch_stack", "try body")?;
        pop_or_underflow(&mut self.exit_releases, "exit_releases", "try body")
    }

    /// Take the innermost `try` and everything entered inside it off the stacks,
    /// so that what is lowered next is code of the construct around it. Owed
    /// back through [`Self::step_back_into_try`].
    pub(crate) fn step_out_of_try(&mut self) -> Result<LeftTry<'ctx>, CodegenError> {
        let scope = pop_or_underflow(&mut self.try_catch_stack, "try_catch_stack", "try exit")?;
        let exit_releases = pop_or_underflow(&mut self.exit_releases, "exit_releases", "try exit")?;
        let above = |depth| Floor { depth };
        Ok(LeftTry {
            exit_releases,
            loops: Pending::detach_above(&mut self.loop_stack, above(scope.loop_depth)),
            cleanups: Pending::detach_above(&mut self.cleanup_stack, above(scope.cleanup_depth)),
            caught_exceptions: Pending::detach_above(
                &mut self.caught_exception_owners,
                above(scope.caught_exception_depth),
            ),
            scope,
        })
    }

    /// Go on inside the `try` that [`Self::step_out_of_try`] took off.
    pub(crate) fn step_back_into_try(&mut self, left: LeftTry<'ctx>) {
        self.try_catch_stack.push(left.scope);
        self.exit_releases.push(left.exit_releases);
        left.loops.reattach(&mut self.loop_stack);
        left.cleanups.reattach(&mut self.cleanup_stack);
        left.caught_exceptions
            .reattach(&mut self.caught_exception_owners);
    }

    /// The innermost open `try` scope, `None` outside every `try`.
    pub(crate) fn innermost_try(&self) -> Option<TryScope<'ctx>> {
        self.try_catch_stack.last().copied()
    }

    /// `true` when a `try` scope is open.
    pub(crate) fn has_open_try(&self) -> bool {
        !self.try_catch_stack.is_empty()
    }

    /// Record `withheld` as what the site routing into the innermost `try`
    /// scope owes as its exception leaves each open `try`; `None` when it owes
    /// nothing.
    ///
    /// The levels are sema's, one per `try` it saw around the site. They are
    /// replayed against the scopes open here, so a count that differs is
    /// refused rather than replayed one scope off.
    pub(crate) fn record_withheld_releases(
        &mut self,
        withheld: &[WithheldLevel],
    ) -> Result<Option<ExitReleaseId>, CodegenError> {
        if withheld.iter().all(|level| level.stmts.is_empty()) {
            return Ok(None);
        }
        if withheld.len() != self.exit_releases.len() {
            return Err(internal_err(msg::EXIT_RELEASE_LEVELS_OUT_OF_STEP));
        }
        let id = ExitReleaseId::after(self.last_exit_release)
            .ok_or_else(|| internal_err(msg::EXIT_RELEASE_IDS_EXHAUSTED))?;
        let releases = self.innermost_exit_releases()?;
        releases.push(ExitRelease {
            id,
            levels: withheld.iter().map(|level| level.stmts.clone()).collect(),
        });
        self.last_exit_release = Some(id);
        Ok(Some(id))
    }

    /// Hand the exit releases of a closed `try` to the enclosing one: the
    /// exception they belong to sits in its slots.
    pub(crate) fn adopt_exit_releases(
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

    /// Assert that no stack holds frames between function bodies, in release
    /// too: a leaked frame is a wrong break target or unwind for the *next*
    /// body, a miscompile with no diagnostic.
    pub(crate) fn assert_clean(&self) {
        // Destructured with no `..`: a stack added to `ScopeStacks` fails to
        // compile until given a verdict, the exhaustiveness the HIR dispatch
        // relies on. Binding a field to `_` *is* that verdict.
        let Self {
            loop_stack,
            try_catch_stack,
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
            cleanup_stack.is_empty(),
            "cleanup_stack leaked across functions: {} cleanup(s) still pending",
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

    /// Pop the innermost loop context, pushed by
    /// `ProgramCodegen::push_loop_context`.
    pub(crate) fn pop_loop(&mut self) -> Result<LoopContext<'ctx>, CodegenError> {
        pop_or_underflow(&mut self.loop_stack, "loop_stack", "loop body")
    }

    /// Pop the innermost cleanup; `lower_synchronized` owns both sides.
    pub(crate) fn pop_cleanup(&mut self) -> Result<Cleanup<'ctx>, CodegenError> {
        pop_or_underflow(
            &mut self.cleanup_stack,
            "cleanup_stack",
            "synchronized block",
        )
    }

    /// Pop the innermost caught-exception owner. Pushed and closed by
    /// `emit_catch_handlers`, which owns both sides of the pair.
    pub(crate) fn pop_caught_exception_owner(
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

    use axle_hir::expr::WithheldLevel;
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::{Addr, Block, Context};

    use super::{internal_err, msg, ExitReleaseId, ScopeStacks, TryScope};
    use crate::ctx::Cleanup;
    use crate::labels;
    use crate::{CodegenOptions, ProgramCodegen};

    /// Where the scopes of a test stand: a block to jump to and a slot to write.
    #[derive(Clone, Copy)]
    struct Anchor<'ctx> {
        block: Block<'ctx>,
        slot: Addr<'ctx>,
    }

    /// The error path the entry exists for: a pop with no frame names the stack
    /// it underflowed. Every door is asked on an empty stack, and the message —
    /// not merely the failure — is what is asserted.
    #[test]
    fn test_pop_scope_stack_on_empty_reports_named_underflow() {
        let mut stacks = ScopeStacks::default();
        let empty = [
            ("loop_stack", stacks.pop_loop().err()),
            ("try_catch_stack", stacks.close_try().err()),
            ("try_catch_stack", stacks.step_out_of_try().err()),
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

    /// A `try` opened over the stacks as they stand.
    fn open_try<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>, at: Anchor<'ctx>) {
        let scopes = &mut cg.state.scopes;
        let scope = TryScope {
            value_slot: at.slot,
            class_slot: at.slot,
            exit_release_slot: at.slot,
            dispatch_bb: at.block,
            cleanup_depth: scopes.cleanup_stack.len(),
            loop_depth: scopes.loop_stack.len(),
            caught_exception_depth: scopes.caught_exception_owners.len(),
        };
        scopes.open_try(scope);
    }

    /// One lock taken and one loop entered.
    fn enter_lock_and_loop<'ctx>(cg: &mut ProgramCodegen<'ctx, '_>, at: Anchor<'ctx>) {
        let lock = cg.pointer_type().const_null();
        cg.state
            .scopes
            .cleanup_stack
            .push(Cleanup::MutexUnlock(lock));
        cg.push_loop_context(at.block, at.block, None, None);
    }

    /// `(tries, loops, cleanups)` on the stacks.
    fn depths(stacks: &ScopeStacks<'_>) -> (usize, usize, usize) {
        (
            stacks.try_catch_stack.len(),
            stacks.loop_stack.len(),
            stacks.cleanup_stack.len(),
        )
    }

    /// Out of a `try`, the stacks hold what was open around it and nothing its
    /// body entered: a jump lowered there targets the loop around the `try`, and
    /// an exit releases the body's lock once. Back in, all of it is open again.
    #[test]
    fn test_step_out_of_try_hides_what_the_body_entered_and_puts_it_back() {
        let context = Context::new();
        let hir = HirProgram::new();
        let mut cg = ProgramCodegen::new_with_opts(
            &context,
            "t",
            StdlibMetadata::empty(),
            &hir,
            CodegenOptions::default(),
        )
        .expect("an empty program sets up");
        let host_ty = FnParams::new().fn_type_void(context.types());
        let host = cg.mcg.module.declare_function("host", host_ty, None);
        let block = cg.ir().append_in(host, labels::LL_ENTRY_BB);
        cg.ir().position(block);
        let slot = cg
            .entry_slot(cg.pointer_type().into(), labels::LL_STACK_ALLOC)
            .expect("the host has an entry block");
        let at = Anchor { block, slot };

        enter_lock_and_loop(&mut cg, at);
        open_try(&mut cg, at);
        enter_lock_and_loop(&mut cg, at);
        open_try(&mut cg, at);
        enter_lock_and_loop(&mut cg, at);

        let inner = cg.state.scopes.step_out_of_try().expect("a try is open");
        assert_eq!(depths(&cg.state.scopes), (1, 2, 2));
        let outer = cg.state.scopes.step_out_of_try().expect("a try is open");
        assert_eq!(depths(&cg.state.scopes), (0, 1, 1));

        cg.state.scopes.step_back_into_try(outer);
        assert_eq!(depths(&cg.state.scopes), (1, 2, 2));
        cg.state.scopes.step_back_into_try(inner);
        assert_eq!(depths(&cg.state.scopes), (2, 3, 3));
    }

    /// What a site under one `try` owes when its exception leaves it.
    fn cleanup() -> Vec<WithheldLevel> {
        vec![WithheldLevel {
            stmts: vec![HirStmt::new(HirStmtKind::Break, Span::dummy())],
        }]
    }

    /// What a site under two `try`s owes: one cleanup as it leaves each.
    fn cleanup_under_two_tries() -> Vec<WithheldLevel> {
        [cleanup(), cleanup()].concat()
    }

    /// With no `try` open there is no frame to register into: the stacks being
    /// out of step is reported, not read as "owes nothing".
    #[test]
    fn test_record_withheld_releases_without_an_open_try_is_reported() {
        let mut stacks = ScopeStacks::default();
        assert!(stacks.record_withheld_releases(&cleanup()).is_err());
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
    fn test_record_withheld_releases_of_nothing_registers_nothing() {
        let mut stacks = ScopeStacks::default();
        assert_eq!(stacks.record_withheld_releases(&[]).ok(), Some(None));
    }

    /// Two registrations in one function get distinct ids, the first being `1`
    /// — `0` is the selector of an exception that owes nothing.
    #[test]
    fn test_record_withheld_releases_numbers_sites_from_one() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        let first = stacks.record_withheld_releases(&cleanup()).ok().flatten();
        let second = stacks.record_withheld_releases(&cleanup()).ok().flatten();
        assert_eq!(first.map(ExitReleaseId::selector), Some(1));
        assert_eq!(second.map(ExitReleaseId::selector), Some(2));
    }

    /// The site registered is the one the innermost `try` replays: it lands in
    /// that frame's list, in registration order.
    #[test]
    fn test_record_withheld_releases_lists_sites_in_the_innermost_frame() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        stacks.exit_releases.push(Vec::new());
        let id = stacks
            .record_withheld_releases(&cleanup_under_two_tries())
            .ok()
            .flatten();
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

    /// A site whose levels do not match the `try` scopes open around it is
    /// refused: replayed one scope off, a level would release a local a handler
    /// still reads.
    #[test]
    fn test_record_withheld_releases_with_levels_out_of_step_is_reported() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        let err = stacks
            .record_withheld_releases(&cleanup_under_two_tries())
            .expect_err("two levels under one open `try`");
        assert_eq!(
            err.to_string(),
            internal_err(msg::EXIT_RELEASE_LEVELS_OUT_OF_STEP).to_string()
        );
    }

    /// Each `try` the exception leaves takes its own level, the innermost
    /// first, and nothing is left once every level has been taken.
    #[test]
    fn test_leave_try_takes_one_level_per_try_left() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        stacks.exit_releases.push(Vec::new());
        stacks
            .record_withheld_releases(&cleanup_under_two_tries())
            .expect("the levels match the open scopes");
        let mut releases = stacks.exit_releases.pop().expect("the inner frame");
        let release = releases.first_mut().expect("one site registered");
        assert_eq!(release.leave_try().len(), 1, "the inner `try`'s level");
        assert_eq!(release.leave_try().len(), 1, "the outer `try`'s level");
        assert!(release.leave_try().is_empty(), "nothing is owed past them");
    }

    /// Ids run out before they wrap onto `0`: the exhaustion is reported rather
    /// than reusing a selector that names no site.
    #[test]
    fn test_record_withheld_releases_past_the_last_id_is_reported() {
        let mut stacks = ScopeStacks::default();
        stacks.exit_releases.push(Vec::new());
        stacks.last_exit_release = Some(ExitReleaseId(NonZeroU32::MAX));
        assert!(stacks.record_withheld_releases(&cleanup()).is_err());
    }
}
