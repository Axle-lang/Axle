//! Per-analysis "has-run" bitmask carried on [`crate::HirProgram`].
//!
//! Extracted from the program container so the heavily-documented
//! `HirProgram` struct stays within the per-file production-line cap
//! (CONV-017). One bit per sema analysis; `HirProgram::assert_analyses_ran`
//! (debug builds) reads it to catch a HIR reaching codegen with a
//! required analysis unrun.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AnalysesRun {
    pub may_throw: bool,
    pub tail_call: bool,
    pub call_effects: bool,
    pub purity: bool,
    pub termination: bool,
    pub cold_fn: bool,
    pub arena_usage: bool,
    pub returns_owned_string: bool,
    pub ffi_string_ownership: bool,
    pub ctor_init: bool,
    pub zero_init: bool,
    pub loop_shape: bool,
    pub alloc_routing: bool,
    pub loop_arena_scope: bool,
    pub loop_unroll: bool,
    pub index_signedness: bool,
    pub main_signature: bool,
    pub tail_expr: bool,
    pub param_abi_attrs: bool,
    pub param_ref_attrs: bool,
    pub load_abi_attrs: bool,
    pub inline_decision: bool,
    pub subclass_closure: bool,
    pub trait_dispatch_rows: bool,
    pub trait_impl_closure: bool,
    pub rtti_layout: bool,
    pub field_layout: bool,
    pub field_inline: bool,
    pub shared_weak_usage: bool,
    pub template_body: bool,
    pub intrinsic_lowering: bool,
    pub address_taken: bool,
    /// [`super::HirFunction::accessor`] is stamped and fresh. The stamp holds
    /// clones of body subtrees, so it is only valid between the pass that writes
    /// it and the consumer that reads it; this bit is what says so.
    pub accessor_shape: bool,
    /// [`super::HirProgram::class_invariants`] is populated. Unlike the accessor
    /// stamp this does not go stale — an edge names field indices, which no pass
    /// renumbers — so the bit records only that the derivation ran.
    pub class_invariants: bool,
    /// The malloc / copy / free idiom has been folded into stamped
    /// [`crate::HirMallocArray::supersedes`] allocations. A consumer that emits
    /// an allocation must honour the field once this is set — the copy and the
    /// free that carried the old contents are gone.
    pub realloc_idiom: bool,
    /// [`super::HirProgram::uses_hash_key`] reflects the final HIR. The
    /// bit is load-bearing because the flag's unset default is the
    /// *unsafe* direction: codegen skips the process-random seed draw and
    /// every hash runs against a key of zero (HashDoS-exposed), with no
    /// diagnostic anywhere.
    pub hash_key_usage: bool,
}
