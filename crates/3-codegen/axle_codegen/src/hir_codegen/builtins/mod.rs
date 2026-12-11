//! Real-call lowering for `HirCallTarget::Builtin(id)`.
//!
//! `lower_builtin_call` routes a call through the `codegen_builtins` table:
//! it reads the row's arity from the L1 `axle_hir::builtins::BUILTINS` SSOT,
//! validates the argument count, and selects the lowering fn — one
//! `(name, lowering)` row per wired builtin, keyed by name so a `BUILTINS`
//! reorder resolves through `id_for` rather than misrouting a raw index.
//!
//! - `__print` / `__println` / `__eprint` / `__eprintln` are the bare prelude
//!   vocabulary (`BuiltinSpec::bare_prelude`; no `use`, no receiver). They
//!   lower to typed `axle_printf_*` / `axle_eprintf_*` wrappers (see [`print`]):
//!   sub-i32 ints sext to i32, `f32` promotes to `f64`, pointers go through
//!   `ptrtoint i64` so the variadic boundary stays well-defined.
//! - `abs` — synthesised by sema's `srem` peephole; lowers to `@llvm.abs.iN`.
//! - Bit-counting / string-byte / hash-key intrinsics forward to a per-area
//!   helper. SIMD lowerings live in the sibling `vector_builtins/` directory,
//!   reached via `HirCallTarget::VectorBuiltin { shape, op }`.
//!
//! Every extern declaration is idempotent: the helpers look the function up in
//! the current module and reuse it, creating it once per compilation unit.

mod bits;
mod cmp3;
mod hash;
mod print;
mod sortkey;
mod string_clone;
mod strings;
mod widen;
mod word;

use bits::family::{BITREVERSE, BSWAP, CTLZ, CTPOP, CTTZ, FSHL, FSHR};
use bits::lower_bit_intrinsic;
pub(in crate::hir_codegen) use hash::{
    define_shared_seed as define_shared_hash_seed, emit_hash_seed_init,
};
use print::{LineEnding, PrintStream};

use axle_common::abi::fn_name;
use axle_hir::{builtins, BuiltinId, HirExpr};

use axle_codegen_core::dispatch::{Arity, BuiltinDispatcher};
use axle_codegen_llvm_kernel::ir::Value;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};

/// One builtin's lowering fn, as a row of [`codegen_builtins`] holds it.
type LowerFn<'ctx, 'hir> =
    fn(&mut ProgramCodegen<'ctx, 'hir>, &[HirExpr]) -> Result<Value<'ctx>, CodegenError>;

/// The back-end's [`BuiltinDispatcher`], specialised to this codegen's
/// carrier / arg / value / error types. Held as a field on
/// `ProgramCodegen`, built once per compilation by
/// [`build_builtin_dispatcher`].
pub(in crate::hir_codegen) type BuiltinRouter<'ctx, 'hir> =
    BuiltinDispatcher<ProgramCodegen<'ctx, 'hir>, HirExpr, Value<'ctx>, CodegenError>;

/// The wired builtins: one `(reserved dispatch name, lowering fn)` row each.
/// A new builtin is one row here, its lowering fn and its L1
/// `axle_hir::builtins::BUILTINS` spec (the name, arity and return sema reads).
/// Keyed by name so a `BUILTINS` reorder resolves through `id_for` instead of
/// misrouting a raw index. The word accesses are not rows: [`lower_builtin_call`]
/// routes them first, one lowering over the access the table names. The `; N`
/// length is compiler-checked, so a row added without bumping it fails to build.
fn codegen_builtins<'ctx, 'hir>() -> [(&'static str, LowerFn<'ctx, 'hir>); 24] {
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
pub(in crate::hir_codegen) fn build_builtin_dispatcher<'ctx, 'hir>(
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

/// `print(a, b, …)` — variadic, no trailing newline, stdout. A thin free fn
/// so the variadic `print::lower_print` (which also takes a [`LineEnding`] and
/// a [`PrintStream`]) fits the dispatcher's `fn(&mut C, &[A])` shape; its three
/// siblings below are the other three corners of the same pair of axes.
fn lower_print<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::None, PrintStream::Stdout)
}

/// `println(a, b, …)` — variadic, appends a trailing newline, stdout.
fn lower_println<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::Newline, PrintStream::Stdout)
}

/// `eprint(a, b, …)` — variadic, no trailing newline, stderr.
fn lower_eprint<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::None, PrintStream::Stderr)
}

/// `eprintln(a, b, …)` — variadic, appends a trailing newline, stderr.
fn lower_eprintln<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    print::lower_print(cg, args, LineEnding::Newline, PrintStream::Stderr)
}

/// Crosses the L1 spec-table arity onto the kernel's own [`Arity`]. The kernel
/// names no domain crate and neither enum is local, so the crossing is a trait
/// of this module with the spec arity as its receiver.
trait ToKernelArity {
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

pub(super) fn lower_builtin_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // A word access is one lowering over the access its row names — the
    // table's width, order, direction and guard — rather than a registry row
    // per combination.
    if let Some(word) = builtins::word_intrinsic(id) {
        let arity = builtins::arity_for(id)
            .map(ToKernelArity::to_kernel)
            .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id.0)))?;
        check_arity(id, arity, args)?;
        return word::lower_word(cg, word.access, args);
    }
    // `lookup` copies the entry out so the `&cg.builtins` borrow ends before
    // `lower` re-borrows `cg`; the kernel's in-place `dispatch` would hold it.
    let (arity, lower) = cg
        .builtins
        .lookup(id.0)
        .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id.0)))?;
    check_arity(id, arity, args)?;
    lower(cg, args)
}

/// Sema checked the call's arity against the same table; a mismatch here is a
/// node rebuilt after that check, and is refused rather than lowered.
fn check_arity(id: BuiltinId, arity: Arity, args: &[HirExpr]) -> Result<(), CodegenError> {
    if arity.accepts(args.len()) {
        return Ok(());
    }
    Err(internal_err(msg::builtin_arity(id.0, arity, args.len())))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
