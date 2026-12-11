//! The translation unit, and defining or folding at its level.
//!
//! [`Module`](Module) is the unit itself — the functions and globals it
//! declares, the linkage each carries, and the IR or bitcode it renders to.
//! Beside it: intrinsic declarations, a bitcode blob merged verbatim or by
//! need, a named Rust leaf folded into the IR as `available_externally` or
//! `linkonce_odr`, an allocator call redirected to its instrumented twin. Each
//! is keyed by symbol name, which is what makes a second request idempotent
//! instead of a second definition.

pub(crate) mod fold;
pub(crate) mod globals;
pub(crate) mod intrinsics;
pub(crate) mod ir_module;
pub(crate) mod redirect;

pub use fold::link::{
    link_bitcode_module, ModuleLinkError, LL_ATTR_PROBE_STACK, LL_ATTR_TARGET_CPU,
    LL_ATTR_TARGET_FEATURES, LL_PROBE_STACK_INLINE_ASM,
};
pub use fold::link_needed::{bitcode_in_creation_order, link_bitcodes_by_need, NeededFold};
pub use fold::native_ir::{NativeIrFoldError, NativeIrLeaf, NativeIrRegistry};
pub use globals::{define_content_addressed, get_or_define_tls_global, GlobalScope};
pub use intrinsics::{
    get_or_create_global, get_or_declare_fn, int_intrinsic_symbol, vector_intrinsic_symbol,
};
pub use ir_module::{Linkage, Module, TlsModel};
pub use redirect::redirect_symbols;
