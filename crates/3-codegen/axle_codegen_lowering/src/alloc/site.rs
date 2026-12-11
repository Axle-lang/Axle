//! `AllocSite`: the caller's description of one `new T(args)`, split from
//! [`super::heap`] (the pipeline) so what a call site hands the allocator is
//! readable without reading the lowering. Its fields travel together through
//! every stage.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::CtorDisposition;

use axle_hir::expr::{HirAllocation, HirArenaAllocation, HirExpr, UnwindReplay};

/// One `new T(args)` site.
#[derive(Clone, Copy)]
pub(crate) struct AllocSite<'a> {
    /// The class being constructed.
    pub ty: TypeId,
    /// The constructor arguments, in source order.
    pub args: &'a [HirExpr],
    /// Whether the constructor has to run here, from
    /// [`HirAllocation::ctor`] or [`HirArenaAllocation::ctor`], never from the
    /// statements after the allocation.
    pub ctor: CtorDisposition,
    /// The owned-local cleanups the post-ctor unwind edge replays, from the
    /// allocation's own [`axle_hir::expr::UnwindEdge`].
    pub unwind: UnwindReplay<'a>,
    /// The destructor an arena-resident object registers with the arena, from
    /// [`axle_hir::expr::HirArenaAllocation::finalizer`]. `None` on every other tier,
    /// whose teardown `drop_insertion` places as statements.
    pub finalizer: Option<FunctionId>,
    /// The constructor this site runs, from `HirAllocation::ctor_fid` /
    /// `HirArenaAllocation::ctor_fid`: a class may declare several, and the
    /// wrong one is a call with the wrong arguments. `None` is a class declaring
    /// none, where codegen falls back to the nearest ancestor's.
    pub ctor_fid: Option<FunctionId>,
}

impl<'a> AllocSite<'a> {
    /// The site of an allocation payload.
    pub(crate) fn new(a: &'a HirAllocation) -> Self {
        Self {
            ty: a.ty,
            args: &a.args,
            ctor: a.ctor,
            unwind: a.unwind.replay(),
            finalizer: None,
            ctor_fid: a.ctor_fid,
        }
    }

    /// The site of an arena allocation, with the finalizer it registers.
    pub(crate) fn arena(a: &'a HirArenaAllocation) -> Self {
        Self {
            ty: a.ty,
            args: &a.args,
            ctor: a.ctor,
            unwind: a.unwind.replay(),
            finalizer: a.finalizer,
            ctor_fid: a.ctor_fid,
        }
    }

    /// A site whose constructor is always invoked (a bare `Foo(args)` call);
    /// `ctor_fid` is `None` where the node carries none.
    pub(crate) fn invoked(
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
}
