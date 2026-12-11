//! `StringLiteral` lowering and the shared `intern_cstring` helper.
//!
//! Two callers reach this module:
//!   1. The `expr` dispatcher, via [`lower`]. A literal is a real Axle `string`
//!      value, so it carries the length header every string has: a global
//!      `{ i64 byte_len, [N+1 x i8] bytes-and-NUL }`, the value being a constant
//!      pointer to the **bytes** (header at `value - 8`, O(1) `length` /
//!      `byteAt`, matching `axle_runtime::marshal`).
//!   2. Sites that need a raw C string (a `printf` format, a panic message, a
//!      registered class name) handed straight to a runtime function: they call
//!      [`intern_cstring`], which emits a header-less global deduped through
//!      `cstring_cache`. The two paths stay separate because a header-less global
//!      returned where a `string` is expected would have its `value - 8` read
//!      garbage; they are distinct Rust types, [`CStringPtr`] against the
//!      `Value` of [`lower`], and only [`CStringPtr::as_c_arg`] spends the
//!      header-less one.
//!
//! Literals are not content-deduped here: `unnamed_addr` lets LLVM / lld fold
//! equal-content globals, and `string_globals` caches by `StringId` so a
//! re-lowered id reuses its global.

use std::ffi::CString;

use axle_common::{limits, IntBits};
use axle_hir::StringId;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::ir::{Global, Pointer, Value};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::types::Packing;
use axle_codegen_llvm_kernel::widths::SignFill;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read;
use crate::labels;

/// Lowers a string literal to a constant pointer to its bytes, behind the length
/// header.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    string: StringId,
) -> Result<Value<'ctx>, CodegenError> {
    let id = string.0;
    let idx = id as usize;
    if let Some(Some(g)) = cg.mcg.string_globals.get(idx) {
        return Ok(byte_ptr_of(cg, *g)?.into());
    }
    let s = read::program::interned_string(cg, id)
        .ok_or_else(|| internal_err(msg::string_id_out_of_range(id)))?;
    // `CString::new` rejects an interior NUL, which would truncate the C view.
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
    // The `i64` forces 8-byte alignment, so data starts at offset 8 and
    // `value - 8` is an aligned length load. `STRING_STATIC_LEN_TAG` marks the
    // buffer static so `axle_string_free` no-ops instead of freeing read-only data.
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
    // The `i64` header needs an 8-byte boundary; the proof is minted here, where
    // the header's width is known.
    global.set_alignment(ProvenAlignment::claim(limits::STRING_HEADER_SIZE as u32)?);

    if cg.mcg.string_globals.len() <= idx {
        cg.mcg.string_globals.resize(idx + 1, None);
    }
    cg.mcg.string_globals[idx] = Some(global);
    Ok(byte_ptr_of(cg, global)?.into())
}

/// The constant pointer to the **first payload byte** of a string global
/// (`global + STRING_HEADER_SIZE`): the `string` value handed to the rest of
/// codegen, with the length header at `- 8`.
fn byte_ptr_of<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    global: Global<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    global
        .pointer_at_byte(limits::STRING_HEADER_SIZE, cg.types(), &cg.abi_layout())
        .ok_or_else(|| internal_err(msg::STRING_LITERAL_NOT_CONSTANT))
}

/// A module-scope, `\0`-terminated C string with **no length header** (a
/// `printf` format, a panic message, a registered class name), handed to a C
/// function and never used as an Axle `string`.
///
/// A `string` value carries an `i64` length at `value - 8`; a `CStringPtr` does
/// not. Both are the same LLVM `ptr`, so nothing in the IR tells them apart and
/// the header read off a C string yields whatever bytes precede it. This type is
/// where the distinction lives: it does not widen into a [`Value`], and the only
/// way to spend it is [`Self::as_c_arg`], named for the one boundary that takes it.
#[derive(Clone, Copy, Debug)]
pub(in crate::hir_codegen) struct CStringPtr<'ctx> {
    address: Pointer<'ctx>,
}

impl<'ctx> CStringPtr<'ctx> {
    /// Wraps a raw address the caller knows is a header-less C string, a
    /// `global_string_ptr` global with no length field in front of it.
    pub(in crate::hir_codegen) fn new(ptr: Pointer<'ctx>) -> Self {
        Self { address: ptr }
    }

    /// The raw pointer as the argument of a C call (`printf`, `panic`, `throw`,
    /// class registration); the one door out, so every site that hands a
    /// header-less string to C names itself.
    pub(in crate::hir_codegen) fn as_c_arg(self) -> Value<'ctx> {
        self.address.into()
    }
}

/// Interns a string as a module-scope C-string global, reusing any earlier one
/// with the same content. Used by the print path for generated format strings
/// and the class-registry prologue; HIR string literals go through [`lower`].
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
