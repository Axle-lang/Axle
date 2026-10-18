//! `AllocSite` — the caller's description of one `new T(args)`.
//!
//! # Why this is its own module
//!
//! Split from [`super::heap`], which owns the allocation *pipeline*: take the
//! storage, build into it. This owns the **question** that pipeline is asked —
//! which class, which arguments, whether the constructor is still owed, which
//! cleanups the unwind edge replays, and what the object registers with its
//! allocator. Those five travel together through every stage (CONV-014), and a
//! reader looking for "what does a call site hand the allocator" should not have
//! to read the lowering to find out.

use axle_hir::{CtorDisposition, FunctionId, HirAllocation, HirExpr, TypeId, UnwindReplay};

/// One `new T(args)` site: the class, its constructor arguments, whether
/// the constructor call is still owed here, and the cleanups the post-ctor
/// unwind edge replays.
///
/// The four fields travel together through the whole allocation pipeline
/// (CONV-014), and grouping them keeps `ctor` next to the `args` it governs
/// instead of trailing as a fifth positional.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct AllocSite<'a> {
    /// The class being constructed.
    pub ty: TypeId,
    /// The constructor arguments, in source order.
    pub args: &'a [HirExpr],
    /// Whether the constructor still has to be invoked here. Read off
    /// [`HirAllocation::ctor`] — never re-derived from the shape of the
    /// statements that follow the allocation.
    pub ctor: CtorDisposition,
    /// The owned-local cleanups the post-ctor unwind edge replays, and the set
    /// they belong to — read off the allocation's own [`axle_hir::UnwindEdge`],
    /// never re-derived here (CONV-001).
    pub unwind: UnwindReplay<'a>,
    /// The destructor an arena-resident object registers with the arena, when
    /// tearing it down does anything — read off
    /// [`axle_hir::HirArenaAllocation::finalizer`], never re-derived from a
    /// registry here (CONV-001). `None` on every other tier: their teardown is
    /// placed by `drop_insertion` as ordinary statements.
    pub finalizer: Option<FunctionId>,
    /// The constructor this site runs, resolved by sema — read off
    /// [`axle_hir::HirAllocation::ctor_fid`] / [`axle_hir::HirArenaAllocation::ctor_fid`],
    /// never re-selected here (CONV-001). A class may declare several; the wrong
    /// one is a call with the wrong arguments, so the choice travels with the
    /// node. `None` is a class that declares none of its own, where codegen
    /// falls back to the nearest ancestor's.
    pub ctor_fid: Option<FunctionId>,
}

impl<'a> AllocSite<'a> {
    /// The site described by an allocation payload, carrying its stamped
    /// constructor disposition, its resolved constructor and its unwind edge.
    pub(in crate::hir_codegen) fn new(a: &'a HirAllocation) -> Self {
        Self {
            ty: a.ty,
            args: &a.args,
            ctor: a.ctor,
            unwind: a.unwind.replay(),
            finalizer: None,
            ctor_fid: a.ctor_fid,
        }
    }

    /// A site whose HIR node carries no splice disposition — an arena
    /// allocation, or a bare `Foo(args)` call expression. Neither is ever
    /// spliced, so the constructor is invoked. `ctor_fid` is the resolved
    /// constructor read off the node, or `None` where the node carries none (a
    /// `Foo(args)` call target has no allocation node to read it from).
    pub(in crate::hir_codegen) fn invoked(
        ty: TypeId,
        args: &'a [HirExpr],
        unwind: UnwindReplay<'a>,
        ctor_fid: Option<FunctionId>,
    ) -> Self {
        Self {
            ty,
            args,
            ctor: CtorDisposition::Invoked,
            unwind,
            finalizer: None,
            ctor_fid,
        }
    }

    /// The same site, registering `dtor` with the arena once constructed.
    ///
    /// Separate from a field on [`Self::invoked`] because only one tier can
    /// answer anything but `None`: a heap or stack object's teardown is placed
    /// by `drop_insertion` as statements in the body, and only an arena object
    /// — whose storage is reclaimed in bulk with nothing walking it — hands its
    /// destructor to the allocator instead.
    pub(in crate::hir_codegen) fn with_finalizer(mut self, dtor: Option<FunctionId>) -> Self {
        self.finalizer = dtor;
        self
    }
}
