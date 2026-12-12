//! [`CondGuard`] — the one-armed region, and [`NullGuard`], that region with
//! its condition and its edge already chosen.

use crate::builder::sealed::Wraps;
use crate::builder::{
    expect_int, Cond, FnBuilder, Instruction, IrError, IrResult, Pointer, Repr, Value,
};
use crate::ir::Block;
use crate::regions::diamond::{BranchOutcome, Diamond};

/// The refusal of an open on a block that already ends: reported before any block of the
/// region is appended, so a refused open leaves the function as it found it.
const OPEN_ON_TERMINATED_BLOCK: &str = "a guard opened on an already-terminated block";

/// A φ joining two `i1` incomings answered something else, which cannot happen
/// — both operands were predicates and LLVM types a φ from them.
const JOINED_PREDICATE_IS_I1: &str = "a phi joining two predicates is an i1";

/// The builder sits in no block, so the skip edge has no predecessor to name.
const GUARD_NO_ENTRY: &str = "CondGuard::open: the builder is in no block";

/// The two blocks a [`CondGuard`] appends, named.
pub struct CondGuardLabels<'a> {
    /// Holds the guarded work.
    pub work: &'a str,
    /// Where the skip edge goes directly, and where the builder is left at the
    /// close.
    pub join: &'a str,
}

/// Which edge of the condition runs the guarded work.
///
/// A named value rather than a positional `bool`: a guard opened on the wrong
/// edge produces IR that verifies and runs the wrong body, which is the one
/// failure here nothing downstream reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardedEdge {
    /// The work runs when the condition holds — every ordinary guard.
    WhenTrue,
    /// The work runs when it does not. A null test reads as "skip when null",
    /// and spelling it the other way would need an `xor` in the IR.
    WhenFalse,
}

/// An open one-armed region `if cond { … }`: two blocks, one branch, builder
/// inside the work.
///
/// Two blocks and not three: the skip edge branches straight to the join
/// instead of through the empty `else` a [`super::CondBranch`] would append.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct CondGuard<'ctx> {
    /// The block holding the `cond_br`, and so the join's predecessor on the
    /// skip edge. Captured at open: that edge has no block of its own.
    entry: Block<'ctx>,
    join: Block<'ctx>,
    branch: Instruction<'ctx>,
}

impl<'ctx> CondGuard<'ctx> {
    /// Open on `cond`, positioning the builder in the work block.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the builder sits in no function or in no block,
    /// or when the current block already has a terminator.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        cond: Cond<'ctx>,
        edge: GuardedEdge,
        labels: CondGuardLabels<'_>,
    ) -> IrResult<Self> {
        fb.require_open_block(OPEN_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let work = fb.append_in(function, labels.work);
        let join = fb.append_in(function, labels.join);
        let entry = fb
            .insert_block()
            .ok_or_else(|| IrError::shape(GUARD_NO_ENTRY))?;
        let branch = match edge {
            GuardedEdge::WhenTrue => fb.cond_br(cond, work, join)?,
            GuardedEdge::WhenFalse => fb.cond_br(cond, join, work)?,
        };
        fb.position(work);
        Ok(Self {
            entry,
            join,
            branch,
        })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach. See [`super::CondBranch::branch`].
    pub fn branch(&self) -> Instruction<'ctx> {
        self.branch
    }

    /// Close a region that produces nothing, leaving the builder at the join.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        fb.branch_to(self.join)?;
        fb.position(self.join);
        Ok(())
    }

    /// Close a region that answers a question: the φ of `work_value` and the
    /// `skip_value` the untaken edge stands for.
    ///
    /// # Errors
    /// Propagates the branch's error and `Diamond::seal`'s.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: Repr<'ctx>,
        work_value: Value<'ctx>,
        skip_value: Value<'ctx>,
        phi_label: &str,
    ) -> IrResult<Value<'ctx>> {
        let work = fb.branch_to_with(self.join, Some(work_value))?;
        fb.position(self.join);
        let skip = BranchOutcome::Reached {
            block: self.entry,
            value: Some(skip_value),
        };
        Diamond::seal(fb, ty, work, skip, phi_label)
    }

    /// The same close for a region whose two paths are both **predicates**.
    ///
    /// No type parameter: a predicate's is `i1` and nothing else. And the
    /// answer keeps its type rather than coming back as a `BasicValueEnum` the
    /// caller assumes back into one — that re-assumption was the only place a
    /// region handed out less than it knew, and it put three sites in codegen
    /// through a door meant for facts the kernel cannot see.
    ///
    /// # Errors
    /// Propagates the branch's error and `Diamond::seal`'s.
    pub fn seal_cond(
        self,
        fb: &FnBuilder<'ctx, '_>,
        work_value: Cond<'ctx>,
        skip_value: Cond<'ctx>,
        phi_label: &str,
    ) -> IrResult<Cond<'ctx>> {
        let bool_ty = fb.bool_type();
        let joined = self.seal(
            fb,
            bool_ty.into(),
            work_value.as_int().into(),
            skip_value.as_int().into(),
            phi_label,
        )?;
        Ok(Cond::wrap(
            expect_int(joined, JOINED_PREDICATE_IS_I1)?.llvm(),
        ))
    }
}

/// The three blocks a [`NullGuard`] names.
pub struct NullGuardLabels<'a> {
    /// Names the `ptr == null` comparison.
    pub compare: &'a str,
    /// Holds the guarded work.
    pub work: &'a str,
    /// Reached by both paths.
    pub join: &'a str,
}

/// An open `if ptr != null { … }` region — [`CondGuard`] with its condition and
/// its edge chosen, carrying no mechanism of its own.
///
/// Several releases must skip a null pointer rather than pass it on: a teardown
/// that walks back to an allocation header cannot be handed one. Naming the
/// shape keeps `is_null` from being spelled at each site, where an inverted
/// `cond_br` reads exactly like the correct one.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct NullGuard<'ctx> {
    guard: CondGuard<'ctx>,
}

impl<'ctx> NullGuard<'ctx> {
    /// Open on `ptr`, positioning the builder in the guarded block.
    ///
    /// # Errors
    /// Propagates [`CondGuard::open`]'s.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        ptr: Pointer<'ctx>,
        labels: NullGuardLabels<'_>,
    ) -> IrResult<Self> {
        let is_null = fb.is_null(ptr, labels.compare)?;
        Ok(Self {
            guard: CondGuard::open(
                fb,
                is_null,
                GuardedEdge::WhenFalse,
                CondGuardLabels {
                    work: labels.work,
                    join: labels.join,
                },
            )?,
        })
    }

    /// The emitted branch, for a caller with a profile to attach.
    pub fn branch(&self) -> Instruction<'ctx> {
        self.guard.branch()
    }

    /// Close a region that produces nothing. See [`CondGuard::close`].
    ///
    /// # Errors
    /// Propagates [`CondGuard::close`]'s.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        self.guard.close(fb)
    }

    /// Close a region that answers a question, with `null_value` on the skipped
    /// path. See [`CondGuard::seal`].
    ///
    /// # Errors
    /// Propagates [`CondGuard::seal`]'s.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: Repr<'ctx>,
        work_value: Value<'ctx>,
        null_value: Value<'ctx>,
        phi_label: &str,
    ) -> IrResult<Value<'ctx>> {
        self.guard.seal(fb, ty, work_value, null_value, phi_label)
    }

    /// [`CondGuard::seal_cond`] for a null guard: the φ of two predicates,
    /// answered as one.
    ///
    /// # Errors
    /// Propagates [`CondGuard::seal_cond`]'s.
    pub fn seal_cond(
        self,
        fb: &FnBuilder<'ctx, '_>,
        work_value: Cond<'ctx>,
        null_value: Cond<'ctx>,
        phi_label: &str,
    ) -> IrResult<Cond<'ctx>> {
        self.guard.seal_cond(fb, work_value, null_value, phi_label)
    }
}
