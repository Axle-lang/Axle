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
    pub trait_vtables: bool,
    pub trait_impl_closure: bool,
    pub rtti_layout: bool,
    pub shared_weak_usage: bool,
    pub template_body: bool,
    pub intrinsic_lowering: bool,
    pub address_taken: bool,
}
