//! The table of wired builtins and the dispatcher built from it.
//!
//! Entry: the `(reserved name, lowering fn)` rows of [`codegen_builtins`], each
//! resolved against the L1 `axle_hir_core::tables::builtins::BUILTINS` spec. Exit: one
//! [`BuiltinRouter`] per compilation, refusing a row the spec does not know.

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;

use axle_hir::expr::HirExpr;

use axle_codegen_kernel::dispatch::{Arity, BuiltinDispatcher};
use axle_codegen_llvm_kernel::ir::Value;

use super::bits::family::{BITREVERSE, BSWAP, CTLZ, CTPOP, CTTZ, FSHL, FSHR};
use super::bits::{self, lower_bit_intrinsic};
use super::print::entries::{lower_eprint, lower_eprintln, lower_print, lower_println};
use super::{cmp3, cpu_level, hash, sortkey, string_clone, strings};
use crate::error::{internal_err, msg, CodegenError};
use crate::ProgramCodegen;

/// One builtin's lowering fn, as a row of [`codegen_builtins`] holds it.
type LowerFn<'ctx, 'hir> =
    fn(&mut ProgramCodegen<'ctx, 'hir>, &[HirExpr]) -> Result<Value<'ctx>, CodegenError>;

/// The back-end's [`BuiltinDispatcher`], specialised to this codegen's
/// carrier / arg / value / error types. Held as a field on
/// `ProgramCodegen`, built once per compilation by
/// [`build_builtin_dispatcher`].
pub(crate) type BuiltinRouter<'ctx, 'hir> =
    BuiltinDispatcher<ProgramCodegen<'ctx, 'hir>, HirExpr, Value<'ctx>, CodegenError>;

/// The wired builtins: one `(reserved dispatch name, lowering fn)` row each.
/// A new builtin is one row here, its lowering fn and its L1
/// `axle_hir_core::tables::builtins::BUILTINS` spec (the name, arity and return sema reads).
/// Keyed by name so a `BUILTINS` reorder resolves through `id_for` instead of
/// misrouting a raw index. The word accesses are not rows: [`lower_builtin_call`]
/// routes them first, one lowering over the access the table names. The `; N`
/// length is compiler-checked, so a row added without bumping it fails to build.
fn codegen_builtins<'ctx, 'hir>() -> [(&'static str, LowerFn<'ctx, 'hir>); 26] {
    [
        (fn_name::PRINT, lower_print),
        (fn_name::PRINTLN, lower_println),
        (fn_name::EPRINT, lower_eprint),
        (fn_name::EPRINTLN, lower_eprintln),
        (fn_name::ABS, bits::lower_abs),
        (fn_name::HASH_KEY, hash::lower_hash_key),
        (fn_name::COMPARE, cmp3::lower_compare),
        (fn_name::SORT_KEY, sortkey::lower_sort_key),
        (fn_name::CTTZ_I32, lower_bit_intrinsic::<{ CTTZ }, 32>),
        (fn_name::CTTZ_I64, lower_bit_intrinsic::<{ CTTZ }, 64>),
        (fn_name::CTLZ_I32, lower_bit_intrinsic::<{ CTLZ }, 32>),
        (fn_name::CTLZ_I64, lower_bit_intrinsic::<{ CTLZ }, 64>),
        (fn_name::POPCNT_I32, lower_bit_intrinsic::<{ CTPOP }, 32>),
        (fn_name::POPCNT_I64, lower_bit_intrinsic::<{ CTPOP }, 64>),
        (fn_name::STRING_BYTE_AT, strings::lower_string_byte_at),
        (fn_name::STRING_WORD_AT, strings::lower_string_word_at),
        (fn_name::STRING_WORD32_AT, strings::lower_string_word32_at),
        (fn_name::STRING_BYTE_LEN, strings::lower_string_byte_len),
        (fn_name::STRING_CLONE, string_clone::lower_string_clone),
        (
            fn_name::BITREVERSE_I64,
            lower_bit_intrinsic::<{ BITREVERSE }, 64>,
        ),
        (fn_name::BSWAP_I64, lower_bit_intrinsic::<{ BSWAP }, 64>),
        (fn_name::ROTL_I64, lower_bit_intrinsic::<{ FSHL }, 64>),
        (fn_name::ROTR_I64, lower_bit_intrinsic::<{ FSHR }, 64>),
        (fn_name::BSWAP_I32, lower_bit_intrinsic::<{ BSWAP }, 32>),
        (
            fn_name::SIMD_HOST_RUNS_V3,
            cpu_level::lower_host_runs::<{ cpu_level::level::V3 }>,
        ),
        (
            fn_name::SIMD_HOST_RUNS_V4,
            cpu_level::lower_host_runs::<{ cpu_level::level::V4 }>,
        ),
    ]
}

/// Build the codegen builtin dispatcher **once** per compilation.
///
/// Resolves each [`codegen_builtins`] row's reserved name to its L1
/// `BuiltinId` and arity, bridges the arity onto the kernel enum, and
/// hands the lot to `BuiltinDispatcher::from_entries`. A row whose name or
/// arity is absent from the L1 `BUILTINS` table is name/spec drift — a
/// construction bug, never a user error — and is **refused** here rather
/// than dropped from the table, which would leave the builtin reachable by
/// nobody with nothing to say so.
pub(crate) fn build_builtin_dispatcher<'ctx, 'hir>(
) -> Result<BuiltinRouter<'ctx, 'hir>, CodegenError> {
    let entries = codegen_builtins()
        .into_iter()
        .map(|(name, lower)| {
            let id = builtins::id_for(name)
                .ok_or_else(|| internal_err(msg::builtin_registry_name_unknown(name)))?;
            let arity = builtins::arity_for(id)
                .ok_or_else(|| internal_err(msg::builtin_spec_missing_arity(id.0)))?;
            Ok((id.0, arity.to_kernel(), lower))
        })
        .collect::<Result<Vec<_>, CodegenError>>()?;
    Ok(BuiltinDispatcher::from_entries(entries))
}

/// Crosses the L1 spec-table arity onto the kernel's own [`Arity`]. The kernel
/// names no domain crate and neither enum is local, so the crossing is a trait
/// of this module with the spec arity as its receiver.
pub(super) trait ToKernelArity {
    fn to_kernel(self) -> Arity;
}

impl ToKernelArity for builtins::Arity {
    fn to_kernel(self) -> Arity {
        match self {
            builtins::Arity::Exact(count) => Arity::Exact(count),
            builtins::Arity::AtLeast(count) => Arity::AtLeast(count),
            builtins::Arity::Variadic => Arity::Variadic,
        }
    }
}
