//! Labels of builtin call sites, FFI string cleanup and RTTI checks.

// ── Builtins ─────────────────────────────────────────────────────────────────
/// LLVM call-site label for the `printf` wrapper emitted by
/// `emit_print_arg`. Disambiguated from `axle_common::abi::fn_name::PRINT`
/// (which is a HIR builtin key, not an LLVM label).
pub const LL_PRINT_CALL: &str = "print";
pub const LL_CSTR: &str = "cstr";
/// The `(name_ptr, class_id)` array `main`'s prologue hands to
/// `axle_register_exception_classes` in one call.
pub const LL_EXCEPTION_CLASS_TABLE: &str = "exception_class_table";

// ── FFI string ownership cleanup ─────────────────────────────────────────────
pub const LL_FFI_STR_PTR: &str = "ffi_str.ptr";
pub const LL_FFI_STR_FREE_CALL: &str = "ffi_str.free";

// ── RTTI ─────────────────────────────────────────────────────────────────────
pub const LL_RTTI_TAG_PTR: &str = "rtti_tag_ptr";
pub const LL_RTTI_TAG_LOAD: &str = "rtti_tag_load";
pub const LL_RTTI_IS_CHECK: &str = "rtti_is_check";
