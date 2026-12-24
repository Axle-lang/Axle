//! **E0740** — a constructor that may complete with a field left at a zero its
//! type does not have, and **E0777** — one that may complete without reaching a
//! base constructor.
//!
//! A `Shared<T>`, `Weak<T>`, owned-object, array, string or function field has
//! no zero value ([`null_places_when_zeroed`]): the null is read back as a live
//! pointer. A constructor that leaves one unwritten on a path that *completes*
//! construction makes the object zero-initialised, and the field's teardown, a
//! read of it or a call through it dereferences that null. A struct field owes
//! each such place inside it, whether the constructor stores the struct whole or
//! field by field. The rule proves, per constructor, that every such place is *definitely assigned* on
//! every path to a normal exit: the field counterpart of the E0010
//! definite-assignment rule, sharing its contract — a forward dataflow carrying
//! "fields assigned so far", intersected at each branch join, with an arm that
//! `return`s / `throw`s (or terminally `break`s / `continue`s) dropped. A
//! `throw` abandons the half-built object, never torn down, so a field
//! unassigned only on a throwing path is fine; a bare `return` is a *normal*
//! exit and must already carry every one.
//!
//! A class with a base (`extends`) is skipped by that half, mirroring
//! `ctor_init`: proving coverage of its *own* fields across the base
//! constructor needs inter-constructor analysis this pass does not model. What
//! that leaves is what **E0777** covers — a derived object is allocated zeroed
//! and its inherited fields are written by the base's constructor, so a
//! completing path that never reaches one leaves that half at zero and every
//! later read of an inherited field reads it, silently. When the constructor
//! set `super(...)` resolves against has no zero-argument entry, the same walk
//! proves the inherited fields written on every completing path: by a
//! `super(...)`, which writes them all, or by the constructor storing each one
//! itself — the shape a synthesised stdlib constructor takes. A `super` under
//! one arm of a branch joins like a field store does.
//!
//! A class that declares **no** constructor assigns no field — the same defect
//! with none of the analysis. In `class Holder { r : Shared<Leaf>; }` the
//! instance's `r` is null, and the load feeding its release carries
//! `!nonnull`, so LLVM reads the path as undefined and deletes the function.
//! [`report_classes_with_no_constructor`] closes it over the same field set and
//! the same constructor index `zero_init` reads — so "has a constructor" cannot
//! mean one thing here and another where the memset is decided. A `struct` is
//! excluded (no constructors by design, built by a literal naming every field),
//! as is a class synthesised from stdlib metadata, whose constructor lives in
//! the stdlib build.
//!
//! [`null_places_when_zeroed`]: axle_hir::program::HirProgram::null_places_when_zeroed

mod facts;
mod fields;
mod no_constructor;
mod rules;

pub use self::rules::check;
