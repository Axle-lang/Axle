//! `StringLiteral` lowering + shared `intern_cstring` helper.
//!
//! Two callers reach this module:
//!   1. The `expr` dispatcher when it sees a `HirExprKind::StringLiteral`,
//!      via [`lower`]. A literal is a real Axle `string` value, so it is
//!      emitted with the length header every string carries — a global
//!      `{ i64 byte_len, [N+1 x i8] bytes-and-NUL }`, and the value is a
//!      constant pointer to the **bytes** (header at `value - 8`,
//!      O(1) `length` / `byteAt`, matching `axle_runtime::marshal`).
//!   2. `builtins::print` / panic sites when they need a raw C-string
//!      (`"%d\n"`, a panic message) that is handed straight to a runtime
//!      function and never used as an Axle `string`. They call
//!      [`intern_cstring`] which emits a plain header-less global and
//!      dedups against `cstring_cache`. Keeping the two paths separate is
//!      load-bearing: a header-less global must never be returned where a
//!      `string` value is expected (its `value - 8` would read garbage).
//!
//! Literals are not content-deduped through a cache here; `unnamed_addr`
//! lets LLVM / lld fold equal-content globals, and `string_globals`
//! caches by `HirStringId` so a re-lowered id reuses its global.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read;
use crate::labels;
use inkwell::module::Linkage;
use inkwell::values::UnnamedAddress;
use inkwell::values::{BasicValueEnum, GlobalValue, PointerValue};

/// Byte size of the length header that precedes every string payload.
const STRING_HEADER: u64 = axle_common::limits::STRING_HEADER_SIZE;

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let idx = id as usize;
    if let Some(Some(g)) = cg.mcg.string_globals.get(idx) {
        return Ok(byte_ptr_of(cg, *g).into());
    }
    let s = read::program::interned_string(cg, id)
        .ok_or_else(|| internal_err(msg::string_id_out_of_range(id)))?;
    // `CString::new` rejects an interior NUL (it would truncate the C
    // view) and appends the terminator; the bytes are valid UTF-8 because
    // the interner holds `String`s.
    let cstr = std::ffi::CString::new(s.as_bytes())
        .map_err(|e| internal_err(msg::interior_nul_in_string(e)))?;
    let data = cstr.as_bytes_with_nul(); // payload + NUL
    let byte_len = (data.len() - 1) as u64;

    let i8_ty = cg.context.i8_type();
    let i64_ty = cg.context.i64_type();
    let arr: Vec<_> = data
        .iter()
        .map(|b| i8_ty.const_int(u64::from(*b), false))
        .collect();
    // `{ i64 byte_len, [N+1 x i8] data }` — the i64 forces 8-byte struct
    // alignment, so the data starts at offset 8 (= the header size) and
    // `value - 8` is an aligned `i64` load of the length. The high bit
    // (`STRING_STATIC_LEN_TAG`) marks this buffer static so a later
    // `axle_string_free` on it no-ops instead of `libc::free`-ing
    // read-only data — the readers mask the tag back off.
    let tagged_len = byte_len | axle_common::limits::STRING_STATIC_LEN_TAG;
    let init = cg.context.const_struct(
        &[
            i64_ty.const_int(tagged_len, false).into(),
            i8_ty.const_array(&arr).into(),
        ],
        false,
    );
    let name = labels::ll_string_global(id);
    let global = cg.mcg.module.add_global(init.get_type(), None, &name);
    global.set_initializer(&init);
    mark_string_global(global);
    global.set_alignment(STRING_HEADER as u32);

    if cg.mcg.string_globals.len() <= idx {
        cg.mcg.string_globals.resize(idx + 1, None);
    }
    cg.mcg.string_globals[idx] = Some(global);
    Ok(byte_ptr_of(cg, global).into())
}

/// Constant pointer to the **first payload byte** of a string global —
/// `global + STRING_HEADER`, past the `i64` length field. This is the
/// `string` value handed to the rest of codegen; its `- 8` slot is the
/// length header.
fn byte_ptr_of<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    global: GlobalValue<'ctx>,
) -> PointerValue<'ctx> {
    let i8_ty = cg.context.i8_type();
    // A design magnitude on an `i64`, and a site with no `FnBuilder` to
    // reach: the address is a constant expression on a global, computed
    // outside any function body. `const_exact` is a `FnBuilder` method, so
    // this stays on the raw door — see `builder::consts` for the split.
    let off = cg.context.i64_type().const_int(STRING_HEADER, false);
    // SAFETY: the global is `{ i64, [.. x i8] }`; the byte payload begins
    // at offset `STRING_HEADER`, in bounds of the global.
    unsafe { global.as_pointer_value().const_in_bounds_gep(i8_ty, &[off]) }
}

/// Tighten every interned string global to `private constant
/// unnamed_addr`, the triple that lets the global be hoisted and
/// deduplicated:
///
/// - `constant` — contents never mutate, so LLVM hoists loads and
///   skips alias analysis on the global.
/// - `Private` linkage — tighter than the default `internal`; lld
///   drops the symbol-table entry entirely.
/// - `unnamed_addr` — the global has identity only by contents, so
///   lld folds equal-content globals (a binary-size win in
///   string-heavy programs).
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
    let global = cg.ir().global_string_ptr(text, label)?;
    mark_string_global(global);
    let ptr = global.as_pointer_value();
    cg.mcg.cstring_cache.insert(text.to_string(), ptr);
    Ok(ptr)
}
