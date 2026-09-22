//! Owned-child inlining — which class-typed fields can be stored *in* their
//! parent instead of behind a pointer to a separate allocation.
//!
//! Entry: a whole [`HirProgram`], after `rtti_layout` has settled which classes
//! are polymorphic. Exit: [`HirProgram::inline_fields`], read by codegen when it
//! lays a class out and when it addresses one of its fields.
//!
//! # Why it exists
//!
//! An Axle class is a reference type, so `class Pair { a : Wrap; b : Wrap; }` is
//! three allocations and two indirections: the pair, and a separate `Wrap`
//! behind each field. When the children live and die with the parent — which is
//! what an `own` field *means* — that is three trips to the allocator where one
//! would do, and a dependent load on every `p.a.value` where a fixed offset
//! would do. The first costs allocator time; the second costs cache lines,
//! because the children are wherever the allocator put them rather than beside
//! the parent that reads them.
//!
//! Inlining the child makes `%T.Pair = { %T.Wrap, %T.Wrap }`: one allocation,
//! one cache line, and `p.a.value` is an offset.
//!
//! # What this analysis decides, and what it does not
//!
//! It decides **eligibility** and nothing else: the set of `(class, field)`
//! pairs whose child provably never outlives, and is never observed apart from,
//! its parent. The layout change reads that set. Separating them is what makes
//! the decision reviewable on its own — an eligibility bug is a use-after-free,
//! and it should not have to be read through a layout diff to be seen.
//!
//! # The gate, and why each clause is load-bearing
//!
//! A field is inlined only when every one of these holds. Each is stated as a
//! reason to refuse, because that is the direction that is safe: a field left
//! alone costs an allocation, a field wrongly inlined is a dangling pointer.
//!
//! * **The field is an owned class.** `Shared<T>` and `Weak<T>` are refcounted
//!   handles to a block others may hold; inlining one would make a co-owner's
//!   reference point into a parent it does not own.
//! * **The child is monomorphic.** Read off [`axle_hir::RttiLayout`], stamped
//!   on the class by `rtti_layout` and the same reading codegen's layout takes:
//!   `Tagless` is the proof that the RTTI tag can never be read, i.e. that the
//!   class can never flow into an `is` check or a trait dispatch. A polymorphic
//!   child could be addressed as a base whose layout the parent does not have.
//! * **Neither side is stdlib, throwable, an async frame, or `extern "C"`.**
//!   Layouts frozen in `stdlib.bc`, the runtime's `ExceptionPayload` ABI, the
//!   coroutine frame's, and the C one an author declared — the same exclusions
//!   [`super::field_layout`] makes, for the same reasons.
//! * **Neither side is part of a class hierarchy.** Inheritance is flattened, so
//!   a derived class re-lists its base's fields in its own layout while every
//!   access still names the base as the field's `origin`: a decision keyed on
//!   the declaring class would reach two layouts and be applied to one. And a
//!   field typed as a base may hold a subclass instance, whose bytes do not fit
//!   a slot sized for the base.
//! * **Every write gives the field a freshly allocated child.** A value that
//!   came from anywhere else is a value somebody else may still hold, and
//!   inlining it would move an object out from under its owner. Both write
//!   forms count: `p.a = new Wrap()` and the field initialiser of a literal
//!   `T { a: new Wrap() }`. The second is unreachable while **E0741** refuses
//!   brace-initialisation of a class — which is precisely why it is handled:
//!   the clause holding it out lives in a diagnostic, not in this gate.
//! * **The child has no destructor.** With one, overwriting the sub-object
//!   would skip a teardown the pointer field performed. Without one there is
//!   nothing to release, so a re-construction in place is exactly a field
//!   overwrite — which is why this analysis needs no "written exactly once"
//!   clause, and could not have one anyway: `ctor_inline` splices a
//!   constructor into its call site long before this runs, so the write that
//!   initialises a field is often not in a constructor by the time it is
//!   read.
//! * **The field is never read except to reach through it.** `p.a.value` is
//!   fine — it never materialises `p.a` as a value anyone keeps. Anything else
//!   (`f(p.a)`, `return p.a`, `q.x = p.a`, `&p.a`) hands the child's address to
//!   a holder whose lifetime this analysis does not bound, and the whole
//!   premise of inlining is that no such holder exists. `p?.a` is refused in
//!   every position, including a receiver's: the null-guarded read does not
//!   reach through, it loads the field into a slot and yields that slot's
//!   value — an address, of a sub-object that has none.
//! * **No type cycle.** A class cannot contain itself by value, directly or
//!   through a chain of inlined fields, or its size is unbounded.
//!
//! A call is judged per argument rather than refused wholesale. The retention
//! question the read rule used to defer is answered by two facts already
//! computed upstream — `nocapture` on the parameter (`param_ref_attrs`) and
//! `no_free` on the callee (`nofree`) — and an argument where both hold is
//! *lent*, not materialised. Refusing every call was what made this feature miss
//! a composition root, the one shape it exists for.
//!
//! # The one read that is not an observation
//!
//! A container owning children earns a **synthesised destructor**, whose body
//! is `free(self.a); free(self.b);` — it reads every owned field as a value.
//! Taken as an observation that refuses every field this feature exists for: a
//! class with owned children is precisely a class with a destructor. It is not
//! one. The release is the operation inlining *deletes*, since a sub-object
//! goes away with its parent, so `free(self.f)` inside `C::__dtor` where `C`
//! declares `f` is exempt — and nothing broader is, because a user-written
//! `drop()` can hand the child anywhere.
//!
//! # This decides; codegen moves
//!
//! Codegen reads [`HirProgram::inline_fields`] through one function,
//! `read::class::inlined_child`, and everything follows from it: the parent's
//! LLVM body holds a `%T.Child` instead of a pointer, a read of the field
//! returns the GEP rather than loading through it, a write constructs into that
//! GEP instead of allocating, and the synthesised destructor's `free` of the
//! field emits nothing. An empty set produces exactly the program this
//! compiler emitted before the analysis existed.

mod gate;
mod scan;

use axle_hir::{HirProgram, TypeId};

/// One field of one class, named the way both the analysis and codegen name it.
type FieldRef = (TypeId, u32);

/// Fill [`HirProgram::inline_fields`] with every field whose child can live
/// inside its parent. Idempotent over an unchanged program.
pub(crate) fn run(program: &mut HirProgram) {
    program.inline_fields.clear();
    // A stdlib build bakes its layouts into `stdlib.bc`; a user unit must
    // reproduce them exactly, and the cheapest guarantee is that neither side
    // inlines anything into a stdlib class.
    if program.is_stdlib_build {
        return;
    }
    let candidates = gate::candidates(program);
    if candidates.is_empty() {
        return;
    }
    let observed = scan::observe(program, &candidates);
    // Both halves are required, and neither implies the other: a field nothing
    // ever writes has no fresh child to inline, and a field written freshly
    // once may still be handed out somewhere else.
    let mut chosen: Vec<FieldRef> = candidates
        .keys()
        .copied()
        .filter(|f| observed.initialised.contains(f) && !observed.disqualified.contains(f))
        .collect();
    // Sorted before the cycle filter so the edge it drops is a function of the
    // program, not of the map's iteration order — two runs over one program
    // must inline the same set.
    chosen.sort_unstable();
    gate::drop_cycles(&mut chosen, &candidates);

    for (parent, index) in chosen {
        program
            .inline_fields
            .entry(parent)
            .or_default()
            .insert(index);
    }
}

/// Whether `program` decided to inline `index` of `parent`.
pub fn is_inlined(program: &HirProgram, parent: TypeId, index: u32) -> bool {
    program
        .inline_fields
        .get(&parent)
        .is_some_and(|set| set.contains(&index))
}
