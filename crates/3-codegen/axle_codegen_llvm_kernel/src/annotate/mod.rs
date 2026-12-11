//! Annotating what was emitted: attributes, and metadata nodes.
//!
//! What the IR already says, plus what the back end knows and LLVM cannot
//! re-derive. [`FnAttrPlan`](FnAttrPlan) is one function's attribute
//! set as comparable data, so a derivation is testable by equality with no LLVM
//! context in reach; [`apply_fn_plan`](apply_fn_plan) is the single
//! site that attaches one, and the one that screens a whole plan before
//! touching LLVM — an operand LLVM would reject, or two parameter entries
//! claiming one slot.
//!
//! A metadata stamp needs no builder — it annotates an instruction that
//! already exists — so [`MdBuilder`](MdBuilder) holds the context
//! alone.

pub(crate) mod attr_plan;
pub(crate) mod attr_plan_validation;
pub(crate) mod attributes;
pub(crate) mod metadata;

pub use attr_plan::{
    allocator_plan, apply_allocator_attrs, apply_fn_plan, AllocSizePlan, FnAttrPlan, ParamAttrPlan,
    ReturnAttrPlan,
};
pub use attributes::{
    apply_call_param_align, name_vector_variants, remove_fn_attr, set_call_site_conv, Access,
    AllocFnKind, AttrKind, MemoryEffectSpec, ProvenAlignment, ValueRange, VectorVariant,
    MAX_CLAIMABLE_ALIGN,
};
pub use metadata::{MdBuilder, MdNode, MdOperand};
