//! The analysis's own vocabulary, and the policy that reads HIR onto it.
//!
//! The kernel sees only `DiffKey { hi, lo }` over `u32`; these three modules are
//! the whole of what turns Axle into that. [`terms`] owns the mapping
//! ([`Term`](terms::Term) → key through [`KeyMap`](terms::KeyMap)), [`decompose`]
//! decides which difference relation a comparison proves, and [`ty_facts`] answers
//! the two type questions every other folder asks. None of them walks a body or
//! holds state.

pub(crate) mod decompose;
pub(crate) mod field_classes;
pub(crate) mod terms;
pub(crate) mod ty_facts;
