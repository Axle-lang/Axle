//! [`Cond`] — the `i1` a branch is allowed to test.
//!
//! LLVM spells a predicate and an integer the same way, and `br` accepts any
//! `i1`: nothing in the type system stops a caller branching on the low bit of
//! a truncated `i64`, which is not a truth but whatever the bottom of some
//! arithmetic left there. The IR verifies and the program takes the wrong arm
//! wherever that bit and the comparison disagree. A distinct type makes it
//! unwritable — the argument [`InBounds`](crate::bounds::InBounds) makes about an
//! index, applied to the predicate.
//!
//! One is produced only by an operation that produces a truth: a comparison, a
//! null test, a boolean constant. [`Cond::assume`] is the one door in from
//! outside, named for what it is, and the cases that legitimately stand behind
//! one are listed on it.

use inkwell::values::IntValue;

use crate::builder::sealed::Wraps;
use crate::builder::Int;

/// An `i1` that came from an operation producing a truth.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cond<'ctx> {
    llvm: IntValue<'ctx>,
}

impl<'ctx> Wraps<'ctx> for Cond<'ctx> {
    type Llvm = IntValue<'ctx>;

    /// Adopt a predicate the kernel just emitted. Crate-private, like every
    /// crossing: the public ways to obtain a `Cond` are the operations that
    /// produce one, and [`Cond::assume`].
    fn wrap(value: IntValue<'ctx>) -> Self {
        Self { llvm: value }
    }

    fn llvm(self) -> IntValue<'ctx> {
        self.llvm
    }
}

impl<'ctx> Cond<'ctx> {
    /// Take `value` as a predicate on the caller's word.
    ///
    /// An assumption rather than a proof, as [`Addr::assume`] is, so a site
    /// laundering an arbitrary integer has to write a word that says so. Four
    /// things stand behind one, each a guarantee made elsewhere:
    ///
    /// * sema typed a HIR expression `bool` and the mapper made that `i1` —
    ///   reached through `ProgramCodegen::lower_cond`, never directly;
    /// * a runtime callee's ABI declares it answers `i1`;
    /// * an LLVM intrinsic's does — `vector.reduce.or` over a mask;
    /// * a layout does: the present flag of a tagged nullable is field 0, and
    ///   the struct type says `i1`.
    ///
    /// [`Addr::assume`]: crate::ir::Addr::assume
    pub fn assume(value: Int<'ctx>) -> Self {
        Self { llvm: value.llvm() }
    }

    /// `true` when this predicate is the constant `false`, so the path it
    /// guards is one no execution takes.
    ///
    /// Asked by the guards that fold rather than emit. Its mirror is **not**
    /// asked there: a guard that always trips is a caller computing something
    /// it did not mean, and belongs in the IR where it can be seen.
    pub fn is_const_false(self) -> bool {
        self.llvm.is_const() && self.llvm.get_zero_extended_constant() == Some(0)
    }

    /// `true` when this predicate is the constant `true`.
    ///
    /// The opposite situation from [`Self::is_const_false`]'s: asked where a
    /// *claim* is made rather than a path guarded, since `llvm.assume(true)`
    /// tells the optimiser nothing and is pure noise in the dump.
    pub fn is_const_true(self) -> bool {
        self.llvm.is_const() && self.llvm.get_zero_extended_constant() == Some(1)
    }

    /// The predicate as an integer, for the paths that store or return it
    /// rather than branch on it — a `bool` local, a `bool` return, a call
    /// argument — and for the kernel's own emission.
    ///
    /// Not a way back to arithmetic: what comes out is the same `i1`, and an
    /// operation wanting a wider integer has to widen it explicitly.
    pub fn as_int(self) -> Int<'ctx> {
        Int::wrap(self.llvm)
    }
}
