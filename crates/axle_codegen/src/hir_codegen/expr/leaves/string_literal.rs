//! `StringLiteral` lowering + shared `intern_cstring` helper.
//!
//! Two callers reach this module:
//!   1. The `expr` dispatcher when it sees a `HirExprKind::StringLiteral`,
//!      via [`lower`].
//!   2. `builtins::print` when it needs to materialise an
//!      auto-generated format string (`"%d\n"`, `"%s"`, …) without
//!      a HIR id. It calls [`intern_cstring`] which dedups against
//!      the same `cstring_cache`.
//!
//! The dedup invariant: any two LLVM globals with the same byte
//! content collapse to one `@.str.N` definition. Sema doesn't
//! intern by content (each `let a = "hi"; let b = "hi";` mints
//! its own `HirStringId`), so without the cache we'd emit a
//! fresh global per occurrence.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use inkwell::module::Linkage;
use inkwell::values::UnnamedAddress;
use inkwell::values::{BasicValueEnum, GlobalValue, PointerValue};

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let idx = id as usize;
    if let Some(Some(g)) = cg.mcg.string_globals.get(idx) {
        return Ok(g.as_pointer_value().into());
    }
    let s = cg
        .hir
        .strings
        .get(idx)
        .ok_or_else(|| internal_err(msg::string_id_out_of_range(id)))?
        .clone();
    if let Some(cached) = cg.mcg.cstring_cache.get(s.as_str()).copied() {
        return Ok(cached.into());
    }
    let bytes = std::ffi::CString::new(s.as_bytes())
        .map_err(|e| internal_err(msg::interior_nul_in_string(e)))?;
    let name = labels::ll_string_global(id);
    // `CString::new` was built from `s.as_bytes()`, which `s` (a
    // `String`) guarantees is valid UTF-8. The `to_str` round-trip
    // is therefore infallible; surface a typed Internal error if a
    // future change ever breaks that invariant rather than silently
    // emitting an empty global.
    let utf8 = bytes
        .to_str()
        .map_err(|e| internal_err(msg::string_utf8_invalid(e)))?;
    let global = cg.mcg.builder.build_global_string_ptr(utf8, &name)?;
    mark_string_global(global);
    if cg.mcg.string_globals.len() <= idx {
        cg.mcg.string_globals.resize(idx + 1, None);
    }
    cg.mcg.string_globals[idx] = Some(global);
    cg.mcg.cstring_cache.insert(s, global.as_pointer_value());
    Ok(global.as_pointer_value().into())
}

/// Tighten every interned string global to `private constant
/// unnamed_addr`. The triple :
///
/// - `set_constant(true)` — the byte sequence never mutates after
///   init, so LLVM can hoist loads out of loops and skip alias
///   analysis on the global.
/// - `set_linkage(Private)` — the global is invisible to the
///   linker's symbol table. `private` is strictly tighter than
///   the default `internal` `build_global_string_ptr` ships ;
///   it lets lld drop the symbol table entry entirely.
/// - `set_unnamed_address(Global)` — semantically the global has
///   no identity, only contents. Lets lld fold equal-content
///   globals across translation units even when the post-LTO
///   linker sees multiple copies (string-heavy programs see a
///   measurable binary-size drop).
fn mark_string_global(global: GlobalValue<'_>) {
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    global.set_unnamed_address(UnnamedAddress::Global);
}

/// Intern a borrowed string as a module-scope C-string global,
/// reusing any prior definition with the same content. Used by
/// the print path for auto-generated format strings; HIR-bound
/// literals route through [`lower`] which dedups against the
/// same cache.
pub(in crate::hir_codegen) fn intern_cstring<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    text: &str,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    if let Some(cached) = cg.mcg.cstring_cache.get(text).copied() {
        return Ok(cached);
    }
    let global = cg.mcg.builder.build_global_string_ptr(text, label)?;
    mark_string_global(global);
    let ptr = global.as_pointer_value();
    cg.mcg.cstring_cache.insert(text.to_string(), ptr);
    Ok(ptr)
}
