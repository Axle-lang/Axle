//! `hash_key(k) : i64` — static dispatch from a generic key's
//! type to the right hash backend.
//!
//! Dispatched here at codegen rather than in sema so the
//! monomorphisation pass stays oblivious: it clones the generic
//! body verbatim, and the `hash_key` call resolves to the right
//! backend at lowering time based on `args[0].ty` (already concrete
//! after sema's instantiation pass).
//!
//! Backend selection:
//!
//! | arg type                         | lowering                                       |
//! |----------------------------------|------------------------------------------------|
//! | `string`                         | `__axle_stdlib_hashing_hashStringSeeded(s, S)` |
//! | `i64`                            | inline SplitMix64 with process seed            |
//! | `i32` / `i16` / `i8` / `boolean` | zext to i64 → inline SplitMix64                |
//! | `User(_)` (class handle)         | ptrtoint to i64 → inline SplitMix64            |
//!
//! Integer keys inline a SplitMix64 mix (xor + two multiplies +
//! two xor-shifts) so the SwissTable probe loop keeps the hash
//! state in registers without a per-call FFI boundary.
//!
//! The seed is a process-random i64 written into the module-local
//! global `@axle_hash_seed` once, at the top of `main`'s prologue,
//! through `__axle_stdlib_random_nextI64`. HashDoS resistance
//! survives — the attacker can't observe the seed and the mix is
//! non-trivial to invert.
//!
//! String keys route through the pure-Axle `hashStringSeeded`
//! (`stdlib/axle/text/hashing.axle`) — FNV-1a over the
//! AxleString's byte buffer with the same `@axle_hash_seed` mixed
//! in. The Axle body inlines `__string_byte_at` /
//! `__string_byte_len` (which lower to `gep i8 + load i8`
//! directly — see `builtins::strings`) so the hot loop has no FFI
//! hop.
//!
//! Compile-time error: `f64` / `f32` keys are rejected — NaN-
//! equality and precision-as-identity are footguns this side
//! intentionally omits.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_common::abi::stdlib_symbol;
use axle_hir::{HirExpr, HirType};
use inkwell::module::Linkage;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicValueEnum, GlobalValue};

const HASHING_MODULE: &str = "std/text/hashing";
const RANDOM_MODULE: &str = "std/numeric/random";
/// Module-local global holding the process-random SplitMix64 seed.
/// Written once by [`emit_hash_seed_init`] from `main`'s prologue;
/// read by every inline integer-key hash. Internal linkage so the
/// symbol can't collide across multiple Axle binaries linked into
/// the same address space (unlikely but cheap to guarantee).
const HASH_SEED_GLOBAL: &str = "axle_hash_seed";

pub(super) fn lower_hash_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if args.len() != 1 {
        return Err(internal_err(msg::hash_key_arity(args.len())));
    }
    // Peel the ownership wrappers sema attaches to user-class
    // bindings (`HeapOwned<User(_)>` / `HeapShared<User(_)>`) so
    // the dispatcher sees the underlying value type. The ABI
    // representation is the same — `i32` handle for user classes,
    // raw bytes for primitives — so the lowering is identical
    // either way.
    let arg_ty = peel_for_hash(args[0].ty.clone());
    let lowered = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::String => call_hash_string(cg, lowered),
        HirType::I64 => inline_mix_i64(cg, lowered),
        HirType::I32 | HirType::I16 | HirType::I8 | HirType::Bool | HirType::Char => {
            let widened = widen_int_to_i64(cg, lowered)?;
            inline_mix_i64(cg, widened)
        }
        // User-class instances are LLVM pointers at the ABI; the
        // pointer identity IS the hash basis (same semantics as
        // Java's default `Object.hashCode()` — distinct `new T(...)`
        // sites get distinct hashes even with structurally-equal
        // fields). `ptrtoint` widens to i64 ; the inline mix then
        // smears the lower bits across the full word so SwissTable
        // probing isn't pathological on the monotonic-allocation
        // case.
        HirType::User(_) => {
            let ptr_v = lowered.into_pointer_value();
            let i64_ty = cg.context.i64_type();
            let int_v = cg
                .mcg
                .builder
                .build_ptr_to_int(ptr_v, i64_ty, labels::LL_NOOP)?;
            inline_mix_i64(cg, int_v.into())
        }
        other => Err(internal_err(msg::hash_key_unsupported_ty(other))),
    }
}

/// Strip `HeapOwned` / `HeapShared` / `Borrow` wrappers from a key
/// type so the dispatcher matches on the underlying primitive /
/// user-class shape. Recursive in case sema ever nests them.
fn peel_for_hash(ty: HirType) -> HirType {
    match ty {
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner) => {
            peel_for_hash(*inner)
        }
        other => other,
    }
}

/// Get-or-create the `@axle_hash_seed : i64` global, zero-initialised
/// at module load. The actual process-random value is written by
/// [`emit_hash_seed_init`] from `main`'s prologue.
fn hash_seed_global<'ctx>(cg: &ProgramCodegen<'ctx, '_>) -> GlobalValue<'ctx> {
    if let Some(g) = cg.mcg.module.get_global(HASH_SEED_GLOBAL) {
        return g;
    }
    let i64_ty = cg.context.i64_type();
    let g = cg
        .mcg
        .module
        .add_global(i64_ty, None, HASH_SEED_GLOBAL);
    g.set_linkage(Linkage::Internal);
    g.set_initializer(&i64_ty.const_zero());
    g
}

/// Emit the runtime call that fills `@axle_hash_seed` with a
/// process-random i64. Invoked from `main`'s prologue
/// (`emit_class_registry`'s sibling) so the seed is set before any
/// user statement runs.
pub(in crate::hir_codegen) fn emit_hash_seed_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let fn_ty = i64_ty.fn_type(&[], false);
    let symbol = stdlib_symbol::mangle(RANDOM_MODULE, "nextI64");
    let func = cg.declare_runtime_fn(&symbol, fn_ty);
    let site = cg
        .mcg
        .builder
        .build_call(func, &[], labels::LL_NOOP)?;
    let seed = cg.call_basic_value(site, msg::HASH_KEY_NATIVE_NO_VALUE.to_string())?;
    let g = hash_seed_global(cg);
    cg.mcg
        .builder
        .build_store(g.as_pointer_value(), seed)?;
    Ok(())
}

/// Inline SplitMix64 (Steele 2014) with a process-random seed.
/// Six scalar ops the optimiser keeps in registers across the
/// SwissTable probe loop, with the seed load folded into the
/// function's hot prologue.
fn inline_mix_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let g = hash_seed_global(cg);
    let seed = cg
        .mcg
        .builder
        .build_load(i64_ty, g.as_pointer_value(), labels::LL_NOOP)?
        .into_int_value();
    let x = v.into_int_value();
    let builder = &cg.mcg.builder;
    // SplitMix64: h = x ^ seed; mix two times; finaliser xor-shift.
    let h0 = builder.build_xor(x, seed, labels::LL_NOOP)?;
    // c1 = 0xbf58476d1ce4e5b9 (signed: -4658895280553007687)
    let c1 = i64_ty.const_int(0xbf58476d1ce4e5b9u64, false);
    let h1 = {
        let shifted = builder.build_right_shift(h0, i64_ty.const_int(30, false), false, labels::LL_NOOP)?;
        let xored = builder.build_xor(h0, shifted, labels::LL_NOOP)?;
        builder.build_int_mul(xored, c1, labels::LL_NOOP)?
    };
    // c2 = 0x94d049bb133111eb (signed: -7723592293110705685)
    let c2 = i64_ty.const_int(0x94d049bb133111ebu64, false);
    let h2 = {
        let shifted = builder.build_right_shift(h1, i64_ty.const_int(27, false), false, labels::LL_NOOP)?;
        let xored = builder.build_xor(h1, shifted, labels::LL_NOOP)?;
        builder.build_int_mul(xored, c2, labels::LL_NOOP)?
    };
    let shifted = builder.build_right_shift(h2, i64_ty.const_int(31, false), false, labels::LL_NOOP)?;
    let h3 = builder.build_xor(h2, shifted, labels::LL_NOOP)?;
    Ok(h3.into())
}

fn call_hash_string<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    s: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Pass the process-random seed as a second arg so pure-Axle
    // `hashStringSeeded` mixes it into the FNV-1a state. The seed
    // lives in `@axle_hash_seed`, populated once by
    // `emit_hash_seed_init` at `main`'s prologue.
    //
    // Ordering invariant: any call to `hash_key` reached BEFORE
    // `main`'s prologue runs observes seed=0 (HashDoS-vulnerable).
    // Holds today because Axle has no static initialisers and
    // `main` is the sole entry point ; adding either would need
    // an explicit re-init hook before this assumption stands.
    let symbol = stdlib_symbol::mangle(HASHING_MODULE, "hashStringSeeded");
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let fn_ty = i64_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::IntType(i64_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty);
    let g = hash_seed_global(cg);
    let seed = cg
        .mcg
        .builder
        .build_load(i64_ty, g.as_pointer_value(), labels::LL_NOOP)?;
    let site = cg
        .mcg
        .builder
        .build_call(func, &[s.into(), seed.into()], labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::HASH_KEY_NATIVE_NO_VALUE.to_string())
}

fn widen_int_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_v = v.into_int_value();
    let i64_ty = cg.context.i64_type();
    if int_v.get_type().get_bit_width() == 64 {
        return Ok(int_v.into());
    }
    let widened = cg
        .mcg
        .builder
        .build_int_z_extend(int_v, i64_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}
