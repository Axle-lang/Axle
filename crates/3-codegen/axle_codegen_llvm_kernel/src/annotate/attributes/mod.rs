//! LLVM attribute attachment — Layer 0 (L0 KERNEL).
//!
//! The HIR-agnostic **mechanism** for stamping or clearing LLVM enum / string /
//! integer-valued attributes on functions, parameters, return slots and direct
//! call sites. A back end decides *which* attribute a given function earns
//! (from what its own front end stamped); these only attach or remove the one they are told to,
//! behind a closed [`AttrKind`] enum so the LLVM spelling can never be a stray
//! literal.
//!
//! Files, by what each answers: [`kind`] the closed attribute set, its
//! zero-payload spellings and the constructors for the valued ones; [`labels`]
//! the spellings of the **valued** attributes alone (the zero-payload ones are
//! `kind`'s, since the enum is the door to them); [`effects`] the `memory(…)`
//! summary, [`align`] the domain of an alignment operand, [`alloc_kind`] the
//! role flags of an allocator, [`declare`] the attachment (and removal,
//! [`remove_fn_attr`]) on a declaration, [`call_site`] the attachment on a
//! call, [`value_range`] the `range` attribute a bounded integer earns, and
//! [`vector_variant`] the vector routines a call names for the loop vectoriser.

mod align;
mod alloc_kind;
mod call_site;
mod declare;
mod effects;
mod kind;
mod labels;
mod value_range;
mod vector_variant;

#[cfg(test)]
pub(crate) use align::align_is_representable;
pub(crate) use align::claimable_align;
pub use align::{ProvenAlignment, MAX_CLAIMABLE_ALIGN};
pub use alloc_kind::AllocFnKind;
pub use call_site::{apply_call_param_align, set_call_site_conv};
pub(crate) use call_site::{apply_call_return_align, apply_call_return_dereferenceable_or_null};
pub use declare::remove_fn_attr;
pub(crate) use declare::{
    apply_fn_alloc_kind, apply_fn_allocsize, apply_fn_attr, apply_fn_memory_effect,
    apply_fn_string, apply_param_align, apply_param_attr, apply_param_dereferenceable,
    apply_param_range, apply_return_align, apply_return_attr, apply_return_dereferenceable,
    apply_return_range, set_call_conv,
};
pub use effects::{Access, MemoryEffectSpec};
pub(crate) use kind::enum_kind_id;
pub use kind::AttrKind;
pub use value_range::ValueRange;
pub use vector_variant::{name_vector_variants, VectorVariant};

#[cfg(test)]
mod tests;
