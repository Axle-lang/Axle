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
//!      [`intern_cstring`], which emits a plain header-less global and
//!      dedups against `cstring_cache`. Keeping the two paths separate is
//!      load-bearing: a header-less global must never be returned where a
//!      `string` value is expected (its `value - 8` would read garbage), so
//!      the two are distinct Rust types — [`CStringPtr`] against the `Value`
//!      [`lower`] answers — and only [`CStringPtr::as_c_arg`] spends the
//!      header-less one.
//!
//! Literals are not content-deduped through a cache here; `unnamed_addr`
//! lets LLVM / lld fold equal-content globals, and `string_globals`
//! caches by `HirStringId` so a re-lowered id reuses its global.

use std::ffi::CString;

use axle_common::{limits, IntBits};

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::ir::{Global, Pointer, Value};
use axle_codegen_kernel::module;
use axle_codegen_kernel::types::Packing;
use axle_codegen_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read;
use crate::labels;

/// Byte size of the length header that precedes every string payload.
const STRING_HEADER: u64 = limits::STRING_HEADER_SIZE;

pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: u32,
) -> Result<Value<'ctx>, CodegenError> {
    let idx = id as usize;
    if let Some(Some(g)) = cg.mcg.string_globals.get(idx) {
        return Ok(byte_ptr_of(cg, *g)?.into());
    }
    let s = read::program::interned_string(cg, id)
        .ok_or_else(|| internal_err(msg::string_id_out_of_range(id)))?;
    // `CString::new` rejects an interior NUL (it would truncate the C
    // view) and appends the terminator; the bytes are valid UTF-8 because
    // the interner holds `String`s.
    let cstr =
        CString::new(s.as_bytes()).map_err(|e| internal_err(msg::interior_nul_in_string(e)))?;
    let data = cstr.as_bytes_with_nul(); // payload + NUL
    let byte_len = (data.len() - 1) as u64;

    let i8_ty = cg.types().int(IntBits::B8);
    let i64_ty = cg.types().int(IntBits::B64);
    let arr: Vec<Value<'ctx>> = data
        .iter()
        .map(|b| i8_ty.const_bits(u64::from(*b), SignFill::Zeroed).into())
        .collect();
    // `{ i64 byte_len, [N+1 x i8] data }` — the i64 forces 8-byte alignment, so
    // data starts at offset 8 and `value - 8` is an aligned `i64` load of the
    // length. The high bit (`STRING_STATIC_LEN_TAG`) marks the buffer static so a
    // later `axle_string_free` no-ops instead of freeing read-only data.
    let tagged_len = byte_len | limits::STRING_STATIC_LEN_TAG;
    let bytes = cg
        .types()
        .const_array(i8_ty.into(), &arr)
        .ok_or_else(|| internal_err(msg::STRING_LITERAL_NOT_CONSTANT))?;
    let init = cg.types().const_struct(
        &[
            i64_ty.const_bits(tagged_len, SignFill::Zeroed).into(),
            bytes.into(),
        ],
        Packing::Padded,
    );
    let name = labels::ll_string_global(id);
    let global = module::define_content_addressed(&cg.mcg.module, &name, init.into());
    // The header is an `i64`, so the global must start at an 8-byte boundary:
    // the proof is minted here, where the header's width is known, and the
    // door takes it rather than a bare operand.
    global.set_alignment(ProvenAlignment::claim(STRING_HEADER as u32)?);

    if cg.mcg.string_globals.len() <= idx {
        cg.mcg.string_globals.resize(idx + 1, None);
    }
    cg.mcg.string_globals[idx] = Some(global);
    Ok(byte_ptr_of(cg, global)?.into())
}

/// Constant pointer to the **first payload byte** of a string global —
/// `global + STRING_HEADER`, past the `i64` length field. This is the
/// `string` value handed to the rest of codegen; its `- 8` slot is the
/// length header.
fn byte_ptr_of<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    global: Global<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    global
        .pointer_at_byte(STRING_HEADER, cg.types(), &cg.abi_layout())
        .ok_or_else(|| internal_err(msg::STRING_LITERAL_NOT_CONSTANT))
}

/// A module-scope, `\0`-terminated C string with **no length header** — a
/// `printf` format, a panic message, a registered class name. It is handed to
/// a C function and never used as an Axle `string`.
///
/// A `string` value carries an `i64` length at `value - 8`; a `CStringPtr`
/// does not. The two are the same LLVM `ptr` at the ABI, so nothing in the IR
/// tells them apart, and reading the header off a C-string yields whatever
/// bytes precede it. This type is therefore where the distinction lives: a
/// `CStringPtr` does not widen into a [`Value`], so it cannot be stored or
/// passed where a `string` is expected — the only way to spend it is
/// [`Self::as_c_arg`], named for the one boundary that takes it.
#[derive(Clone, Copy, Debug)]
pub(in crate::hir_codegen) struct CStringPtr<'ctx> {
    address: Pointer<'ctx>,
}

impl<'ctx> CStringPtr<'ctx> {
    /// Wrap a raw address the caller knows is a header-less C string — a
    /// `global_string_ptr` global with no length field in front of it.
    pub(in crate::hir_codegen) fn new(ptr: Pointer<'ctx>) -> Self {
        Self { address: ptr }
    }

    /// The raw pointer as the argument of a C call — `printf`, `panic`,
    /// `throw`, class registration. The one door out of this type, so every
    /// site that hands a header-less string to C names itself.
    pub(in crate::hir_codegen) fn as_c_arg(self) -> Value<'ctx> {
        self.address.into()
    }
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
) -> Result<CStringPtr<'ctx>, CodegenError> {
    if let Some(cached) = cg.mcg.cstring_cache.get(text).copied() {
        return Ok(cached);
    }
    let global = cg.ir().global_string_ptr(text, label)?;
    let ptr = CStringPtr::new(global.address());
    cg.mcg.cstring_cache.insert(text.to_string(), ptr);
    Ok(ptr)
}
