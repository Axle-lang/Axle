//! `simd_host_runs_v3()` and `simd_host_runs_v4()` — whether the host the
//! program runs on is at least `x86-64-v3`, or `x86-64-v4`.
//!
//! Sema's `simd_multiversion` puts the calls at the head of a function that
//! carries a copy, the v4 test ahead of the v3 one; no source spells them.
//!
//! The answer is one load of the byte `__axle_simd_init` wrote at startup (the
//! runtime's `CpuLevel` ordinal), compared with the level both sides read from
//! `axle_common::limits`.
//!
//! The two builtins are one lowering over the level a row names: the level is a
//! fact of the row, never an operand read off the call's HIR. The byte is
//! declared here, not defined: the runtime archive defines it, and it is read
//! without an atomic instruction because the entry thread stores it before any
//! user code or thread runs, and a later init stores the same value.

use axle_common::abi::symbol;
use axle_common::{limits, IntBits};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::ir::Value;

use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// The load of the CPU-level byte, compared with `LEVEL`, one of
/// `limits::SIMD_CPU_LEVEL_V3` and `limits::SIMD_CPU_LEVEL_V4`.
pub(super) fn lower_host_runs<'ctx, 'hir, const LEVEL: u8>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let byte = cg.types().int(IntBits::B8);
    let level_byte = match cg.mcg.module.global(symbol::SIMD_CPU_LEVEL) {
        Some(declared) => declared,
        None => cg.mcg.module.declare_global(symbol::SIMD_CPU_LEVEL, byte),
    };

    let level = cg
        .ir()
        .load(byte, level_byte.address(), labels::LL_SIMD_CPU_LEVEL)?;
    let wanted = cg.ir().const_int(IntBits::B8, i128::from(LEVEL))?;
    let runs_level = cg.ir().int_compare(
        IntCmp::ordered(OrderRel::Ge, Signedness::Unsigned),
        level,
        wanted,
        labels::LL_SIMD_HOST_RUNS,
    )?;
    Ok(runs_level.into())
}

/// The levels the two builtins stand for, as the rows of `codegen_builtins`
/// name them.
pub(super) mod level {
    use super::limits;

    /// `simd_host_runs_v3`.
    pub(in crate::builtins) const V3: u8 = limits::SIMD_CPU_LEVEL_V3;
    /// `simd_host_runs_v4`.
    pub(in crate::builtins) const V4: u8 = limits::SIMD_CPU_LEVEL_V4;
}
