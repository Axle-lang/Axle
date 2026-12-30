//! Allocation payloads: the node shapes that create a value (`new`, arena and heap allocation, struct and array construction).
//!
//! Each carries the strategy and teardown facts sema stamps; codegen reads them.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AllocEscape, ArrayCountProof, CtorDisposition, FrameConfinement, HirAllocStrategy,
};

use crate::expr::{HirExpr, HirReallocSource, ObjectAllocRef, UnwindEdge};

/// One segment of an [`crate::expr::HirExprKind::ArrayConcat`]: either a single
/// plain element, or a spread whose source array's elements are all copied
/// in. The element type of every segment matches the concat result's
/// element type (checked by sema before this node is built).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirArraySegment {
    /// A single element `v`, contributing exactly one slot. `v.ty` is the
    /// array element type (numeric widening already applied by sema).
    One(HirExpr),
    /// A spread source `s : T[]` (Static or Dynamic), contributing all of
    /// its elements. Codegen reads its runtime length and copies each slot.
    Spread(HirExpr),
}

impl HirArraySegment {
    /// The inner expression carried by the segment — a plain element or a
    /// spread source. Both variants carry one `HirExpr`; walkers descend
    /// through this accessor instead of re-matching the two arms.
    pub fn inner(&self) -> &HirExpr {
        match self {
            HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
        }
    }

    /// Mutable mirror of [`Self::inner`].
    pub fn inner_mut(&mut self) -> &mut HirExpr {
        match self {
            HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
        }
    }
}

/// Field-initialiser for a struct literal.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFieldInit {
    pub index: FieldIndex,
    pub value: HirExpr,
    pub span: Span,
}

/// Payload shared by `HeapAlloc`, `StackAlloc`, `SharedAlloc` — the
/// allocation kind is discriminated by the enclosing `HirExprKind`
/// variant.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema_passes::hir_analyses::alloc_routing`. Codegen
    /// dispatches on the variant; the default
    /// [`HirAllocStrategy::LibcUnzeroed`] is overridden by sema for
    /// every reachable allocation site.
    pub strategy: HirAllocStrategy,
    /// Whether this site still owes a constructor call, or had the
    /// constructor's body spliced into it — see [`axle_hir_core::verdict::CtorDisposition`].
    ///
    /// A node field rather than a program-level set of allocation node ids,
    /// because the set does not survive a clone: inlining and generic
    /// instantiation renumber the nodes they copy, so a spliced site's clone
    /// either loses its entry (and invokes the constructor a second time, over
    /// an object the splice already built) or inherits an entry minted for
    /// another node (and skips a constructor that never ran).
    ///
    /// Not persisted: the splice is performed per compilation, and a serialised
    /// body carries the shape without the rewrite. A fresh compilation starts at
    /// [`axle_hir_core::verdict::CtorDisposition::Invoked`], which constructs every object
    /// exactly once.
    #[serde(skip)]
    pub ctor: CtorDisposition,
    /// Whether the value allocated here outlives the scope that made it —
    /// stamped by `axle_sema_passes::hir_passes::escape`'s mandatory analysis, read by
    /// its optional promotion and by `drop_insertion`.
    ///
    /// A node field for the same reason `ctor` is one: a spliced or instantiated
    /// clone carries its own answer. Not persisted — the analysis runs per
    /// compilation, and a serialised body carries the shape without the verdict.
    /// See [`axle_hir_core::verdict::AllocEscape`] for which way its default runs.
    #[serde(skip)]
    pub escape: AllocEscape,
    /// The cleanups the frame's unwind edge must replay when this allocation's
    /// constructor throws — see [`UnwindEdge`]. An allocation is a
    /// raising site because the constructor it invokes is an ordinary call.
    ///
    /// Not persisted: the list names the owned locals of one frame in one
    /// build, and a serialised body is re-lowered into a compilation that never
    /// saw them. A fresh build starts unstamped, which replays nothing.
    #[serde(skip)]
    pub unwind: UnwindEdge,
    /// The constructor this site runs, resolved by sema against the class's
    /// overload set (arity, then argument types).
    ///
    /// A class may declare several constructors; which one a `new C(…)` runs is
    /// decided once during lowering, and codegen calls the resolved
    /// [`FunctionId`] rather than re-selecting by class — a class with two
    /// constructors would otherwise always call whichever the index happened to
    /// name first, with the wrong arguments. `None` is the class that declares
    /// none of its own: codegen falls back to the nearest ancestor's, the walk
    /// it has always done.
    ///
    /// Not persisted, and the schema is untouched by it: the value is a
    /// **resolution** of this site, and the reader that wants it is the pass
    /// that runs in this compilation. A body carried in the stdlib metadata
    /// arrives with `None` and stays `None` — its construction sites are
    /// re-lowered where they are instantiated, not decoded.
    #[serde(skip)]
    pub ctor_fid: Option<FunctionId>,
}

impl HirAllocation {
    /// Stamp the resolved constructor, or remap it when the instantiation
    /// rewrite moves the function table. A named door (CONV-040): the lowering
    /// stamps it at construction and `type_id_rewrite` remaps it through here,
    /// so `git grep set_ctor_fid` names every writer.
    pub fn set_ctor_fid(&mut self, ctor: Option<FunctionId>) {
        self.ctor_fid = ctor;
    }

    /// Stamp [`Self::escape`] — the fact's one write door.
    /// `hir_passes::escape`'s mandatory analysis concludes it in two steps:
    /// the verdict from the escape walk, then the refinement of an
    /// [`AllocEscape::Escapes`] whose every escape is a launch the frame awaits
    /// into [`AllocEscape::EscapesToJoinedTasks`], once the launches' handovers
    /// are written.
    pub fn set_escape(&mut self, escape: AllocEscape) {
        self.escape = escape;
    }

    /// Stamp [`Self::ctor`] — the fact's one write door.
    /// `hir_passes::ctor_inline` is the single pass that splices a constructor
    /// body into the site.
    pub fn set_ctor(&mut self, ctor: CtorDisposition) {
        self.ctor = ctor;
    }
}

/// Payload for `ArenaAlloc` — like `HirAllocation` plus the arena
/// id the object is pinned to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArenaAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    pub arena: ArenaId,
    /// Always [`HirAllocStrategy::ArenaBump`]. The field exists so
    /// codegen reads every allocation variant the same way.
    pub strategy: HirAllocStrategy,
    /// The cleanups the frame's unwind edge must replay when this allocation's
    /// constructor throws — see [`UnwindEdge`]. Same contract as
    /// [`HirAllocation::unwind`]: the arena tier changes where the object
    /// lives, not whether its constructor can raise.
    ///
    /// Not persisted, for the same reason.
    #[serde(skip)]
    pub unwind: UnwindEdge,

    /// The constructor this site runs, carried over from the `HeapAlloc` the
    /// escape promotion rewrote — same fact, same resolution, and the same
    /// reason it lives on the node rather than being re-derived in codegen
    /// (CONV-001). `None` for a class that declares no constructor of its own.
    ///
    /// Not persisted: a resolution, recomputed every compilation, not a datum
    /// of the blob. The schema is untouched.
    #[serde(skip)]
    pub ctor_fid: Option<FunctionId>,

    /// Whether this site still owes a constructor call, carried over from the
    /// `HeapAlloc` the escape promotion rewrote: `ctor_inline` splices the
    /// constructor body at the site before the tier is decided, and a promoted
    /// site that invoked the constructor again would call it with the arguments
    /// the splice already consumed.
    ///
    /// Not persisted, for the reason [`HirAllocation::ctor`] is not.
    #[serde(skip)]
    pub ctor: CtorDisposition,

    /// The destructor this object registers with the arena, when tearing it
    /// down does anything.
    ///
    /// `None` is the common case and the arena's reason to exist: a plain-data
    /// object is reclaimed by the rewind and registers nothing, so the reclaim
    /// stays O(chunks). `Some(f)` makes codegen emit one
    /// `axle_arena_push_finalizer(obj, f)` after the constructor, and the
    /// scope's rewind runs it before recycling the chunk.
    ///
    /// Stamped by `hir_passes::escape::arena` at the moment it decides the
    /// tier, because that is where both halves of the question are in hand:
    /// whether this allocation may live in the arena, and whether its class's
    /// [`Finalization`](axle_hir_core::verdict::Finalization) leaves anything to run. Codegen
    /// reads the field and resolves no registry of its own (CONV-001).
    #[serde(skip)]
    pub finalizer: Option<FunctionId>,
}

impl HirArenaAllocation {
    /// The same object built on the heap: nothing is registered with the arena, and
    /// whoever takes the site back states its escape again.
    pub fn rebuilt_on_the_heap(self) -> HirAllocation {
        HirAllocation {
            ty: self.ty,
            args: self.args,
            strategy: HirAllocStrategy::default(),
            ctor: self.ctor,
            escape: AllocEscape::Unproven,
            unwind: self.unwind,
            ctor_fid: self.ctor_fid,
        }
    }

    /// Remap the resolved constructor when the instantiation rewrite moves the
    /// function table — the same door as [`HirAllocation::set_ctor_fid`], on
    /// the node the escape promotion rebuilds a `HeapAlloc` into. A named door
    /// (CONV-040).
    pub fn set_ctor_fid(&mut self, ctor: Option<FunctionId>) {
        self.ctor_fid = ctor;
    }
}

impl HirExpr {
    /// The constructor disposition of an allocation node of any tier (heap,
    /// stack, arena, shared); `None` for every other node.
    ///
    /// The one question "was this site's constructor spliced?", so a consumer
    /// that asks it of a container never has to list the tiers itself.
    pub fn alloc_ctor_disposition(&self) -> Option<CtorDisposition> {
        match self.as_object_alloc()? {
            ObjectAllocRef::Heap(a) | ObjectAllocRef::Stack(a) | ObjectAllocRef::Shared(a) => {
                Some(a.ctor)
            }
            ObjectAllocRef::Arena(a) => Some(a.ctor),
        }
    }
}

/// Struct literal payload — `StructName { field: value, … }`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirStructInit {
    pub ty: TypeId,
    pub fields: Vec<HirFieldInit>,
    /// Span of just the type identifier (`StructName`). Used by the
    /// LSP semantic-tokens handler to colour only the type name.
    pub name_span: axle_diagnostics::Span,
}

/// `new T[count]` — typed array allocation payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirNewArray {
    pub elem: HirType,
    pub count: Box<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema_passes::hir_analyses::alloc_routing::strategy::decide_new_array`.
    pub strategy: HirAllocStrategy,
    /// What sema proved about `count`, which decides the two guards codegen
    /// emits (the sign test and the size-overflow trap). The sign guard is
    /// seeded through [`Self::set_count_check`] by `hir_analyses::alloc_routing`,
    /// then both halves are concluded through
    /// [`HirExprKind::set_array_count_proof`](crate::expr::HirExprKind::set_array_count_proof)
    /// by `hir_analyses::array_count_check_downgrade`.
    ///
    /// Never serialised, so a body carried in the stdlib metadata arrives with
    /// both guards and is re-stamped by the compile that consumes it. Boxed, as on
    /// `ArrayRepeat`: inline, it would make this the largest expression payload
    /// and grow every `HirExpr` in the program.
    #[serde(skip)]
    pub count_proof: Box<ArrayCountProof>,
    /// What the data region holds on return — see [`DataInit`]. Zeroed unless
    /// the author wrote `new unzeroed T[n]` or `unzeroed_alloc` proved the buffer
    /// fully written before any read or teardown. The builder states the written
    /// request in the literal; after it, [`Self::set_data_init`] has two callers,
    /// both run before `alloc_routing` derives the tier from it:
    /// [`crate::stmt::HirStmt::set_declared_array_unwritten`], the door of the proofs
    /// (`unzeroed_alloc` and the calloc elision of `array_idioms`, which only move
    /// toward `Unzeroed`), and [`Self::settle_unzeroed_request`], which moves a
    /// request back to `Zeroed` for an element that owns something.
    ///
    /// The header records `length = count`, so the scope-exit per-element walk
    /// over an owning-element buffer visits every slot: zeroed slots read as
    /// null and release nothing (an `ArrayList` capacity beyond its length), where
    /// an uninitialised slot would be a garbage pointer.
    ///
    /// Persisted: a generic body carried in the stdlib metadata arrives with the
    /// proof already made, and a decoded default would put the clearing pass
    /// back. [`DataInit::Zeroed`] is the safe direction for a blob that predates it.
    #[serde(default)]
    pub data_init: DataInit,
    /// The buffer this allocation **supersedes**, when the surrounding
    /// allocate / copy / free is one `realloc` written out — see
    /// [`crate::expr::HirReallocSource`]. Stamped by
    /// `axle_sema_passes::hir_passes::idioms::realloc_idiom`, which also deletes the copy and
    /// the free it subsumes, so a consumer that ignores this field would emit an
    /// allocation whose contents are never carried over.
    ///
    /// Defaults to `None`, the conservative value: an unrecognised shape stays
    /// four independent statements and behaves exactly as before.
    ///
    /// **Never serialised**, and the recogniser is barred from the stdlib build
    /// because of it. The payload holds node ids from the body it was recognised
    /// in, and a generic stdlib method is monomorphised per user compile — a
    /// carried stamp would name a numbering the instance does not share.
    ///
    /// Unlike [`crate::program::HirFunction::accessor`], which is also skipped, this stamp
    /// cannot simply be re-derived: recognising it **deletes** the copy and the
    /// free, so a serialised body that had been rewritten would arrive with the
    /// shape consumed and the stamp gone — an allocation nothing fills. The two
    /// halves travel together or not at all, which is why
    /// `axle_sema_passes::hir_passes::idioms::realloc_idiom` returns early on
    /// `HirProgram::is_stdlib_build`.
    #[serde(skip)]
    pub supersedes: Option<Box<HirReallocSource>>,
    /// Whether the buffer is reachable only from the frame that allocates it —
    /// see [`FrameConfinement`]. Written through [`Self::set_confinement`] by
    /// `axle_sema_passes::hir_passes::escape`, read by `hir_analyses::alloc_routing`'s
    /// one classifier, which both the allocation tier and the scope-exit release
    /// consult.
    ///
    /// Persisted, unlike the node-id-bearing stamps beside it: a generic body
    /// carried in the stdlib metadata already holds the release decided against
    /// this verdict, so a decoded default would put the buffer back on the heap
    /// with its release withheld. The default, [`FrameConfinement::Escapes`],
    /// keeps the heap tier.
    #[serde(default)]
    pub confinement: FrameConfinement,
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS: TypeId = TypeId::new(4);
    const CONSTRUCTOR: FunctionId = FunctionId::new(9);
    const DESTRUCTOR: FunctionId = FunctionId::new(11);

    /// The constructor stays the site's: running it again, or not at all, would build
    /// another object. The escape is no longer known, and the arena runs nothing for it.
    #[test]
    fn test_rebuilt_on_the_heap_keeps_the_object_and_forgets_the_arena() {
        for ctor in [CtorDisposition::Invoked, CtorDisposition::InlinedAtSite] {
            let in_the_arena = HirArenaAllocation {
                ty: CLASS,
                args: Vec::new(),
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::default(),
                unwind: UnwindEdge::default(),
                ctor_fid: Some(CONSTRUCTOR),
                ctor,
                finalizer: Some(DESTRUCTOR),
            };
            let on_the_heap = in_the_arena.rebuilt_on_the_heap();
            assert_eq!(on_the_heap.ty, CLASS);
            assert_eq!(on_the_heap.ctor, ctor);
            assert_eq!(on_the_heap.ctor_fid, Some(CONSTRUCTOR));
            assert_eq!(on_the_heap.escape, AllocEscape::Unproven);
        }
    }
}
