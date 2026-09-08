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
//! | arg type                         | lowering                                          |
//! |----------------------------------|---------------------------------------------------|
//! | `string`                         | `__axle_stdlib_hashing_hashStringSeeded(s, k0, k1)` |
//! | `i64`                            | inline double-keyed SplitMix64                    |
//! | `i32` / `i16` / `i8` / `bool` / `char` | zext to i64 → inline double-keyed SplitMix64 |
//! | `User(_)` (class handle)         | ptrtoint to i64 → inline double-keyed SplitMix64  |
//!
//! Integer keys inline `splitmix64(x ^ k0) ^ k1` (xor + two
//! multiplies + two xor-shifts + two key-xors) so the SwissTable
//! probe loop keeps the hash state in registers without a per-call
//! FFI boundary. The post-XOR with `k1` is what makes the keying
//! non-recoverable: SplitMix64 is a public bijection, so a single
//! observed `splitmix64(x ^ k0)` would leak `k0` — masking the
//! output with an independent `k1` blocks that inversion.
//!
//! The key is a 128-bit OS-CSPRNG seed split across two module-local
//! globals, `@axle_hash_seed_lo` (`k0`) and `@axle_hash_seed_hi`
//! (`k1`), written once at the top of `main`'s prologue through two
//! `__axle_stdlib_random_nextI64` draws (xoshiro256** seeded from
//! `getrandom`). HashDoS resistance holds: the attacker can neither
//! guess the seed (OS entropy) nor recover it from outputs.
//!
//! String keys route through the pure-Axle `hashStringSeeded`
//! (`stdlib/axle/text/hashing.axle`) — a keyed multiply-mix over the
//! AxleString's byte buffer, finalised through a `k1`-keyed SplitMix
//! step. The Axle body inlines `__string_byte_at` /
//! `__string_byte_len` (which lower to `gep i8 + load i8`
//! directly — see `builtins::strings`) so the hot loop has no FFI
//! hop.
//!
//! Compile-time error: `f64` / `f32` keys are rejected — NaN-
//! equality and precision-as-identity are footguns this side
//! intentionally omits.
//!
//! # Why the string path is not AES-NI
//!
//! `aesenc` is a full diffusion round in about one cycle per 16 bytes, so
//! an aHash-style hasher built on it would recover what SipHash-1-3 costs on
//! hash-dominated workloads. It is deliberately not
//! taken, and the reason is a property rather than an effort estimate: the
//! aHash family has **no proof**; its author states it is DoS-resistant by
//! construction. Trading an analysed primitive for a fast plausible one is
//! a defensible choice for a hash table, but it is a choice, and the
//! hasher this one replaced is the argument for writing it down — its doc
//! claimed a property it had never argued.
//!
//! SipHash-1-3 is what ships: analysed, and at parity with Rust's own
//! default. The two paths need to be equally good, not equal.
//!
//! The route is recorded for whenever that trade is worth revisiting.
//! [`call_hash_string`] is the single site that turns `hash_key(string)`
//! into the stdlib call, so the branch belongs there — target has AES-NI,
//! emit inline; otherwise keep the call. Two constraints shape it:
//!
//! - **The AES path cannot live in the stdlib.** The blob is merged whole
//!   by `link_in_module`, not per referenced symbol, so an `.axle`
//!   function containing `aesenc` would land in every module including
//!   non-x86 ones, and the `-O0` pipeline
//!   (`always-inline,mem2reg,sroa,simplifycfg`) has no `globaldce` to
//!   remove it — it would reach ISel and fail. It has to be emitted here.
//! - **AES-NI is not implied by the target.** `CodegenOptions::target`
//!   now reaches codegen, but a `TargetSpec` names a platform and an
//!   architecture; AES-NI is orthogonal to both and to the
//!   `x86-64-v{2,3,4}` levels `simd_dispatch::cpu_features` ranks, so it
//!   needs its own `cpuid` bit (leaf 1, `ECX` bit 25) plus a CLI override
//!   for cross compilation. That probe is deliberately **not** added
//!   until something reads it.
//!
//! `hashString(s)` — the content hash documented stable across runs —
//! calls `hashStringSeeded` directly rather than through this builtin, so
//! only `hash_key` would ever take an AES path, and its digest is already
//! process-random. Nothing can depend on its value, so there is no
//! cross-target stability constraint to satisfy. The verification bar is
//! the one the SipHash vectors met: known-answer vectors *proven to move*
//! when a round is dropped or a constant changed.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels::{self, LL_HASH_SEED_HI, LL_HASH_SEED_LO};
use axle_codegen_kernel::{expect_int, expect_ptr, get_or_create_global};
use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
use axle_common::hashing::{
    SPLITMIX64_MUL1, SPLITMIX64_MUL2, SPLITMIX64_SHIFT1, SPLITMIX64_SHIFT2, SPLITMIX64_SHIFT3,
};
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicValueEnum, GlobalValue};
use inkwell::AddressSpace;

pub(super) fn lower_hash_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Arity (exactly one key) is guaranteed by the builtin dispatcher's
    // `Arity::Exact(1)` check before this lowering runs.
    // Peel the ownership wrappers sema attaches to user-class
    // bindings (`HeapOwned<User(_)>` / `HeapShared<User(_)>`) so
    // the dispatcher sees the underlying value type. The ABI
    // representation is the same — `i32` handle for user classes,
    // raw bytes for primitives — so the lowering is identical
    // either way. `HirType::peel_hash_key` is the single source of
    // truth for the predicate (mirrors `is_nonnull_pointer`).
    let arg_ty = args[0].ty.peel_hash_key().clone();
    let lowered = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::String => call_hash_string(cg, lowered),
        HirType::I64 | HirType::U64 => inline_mix_i64(cg, lowered),
        // Every narrow key widens by `zext`, signed or not: the hash is over
        // the key's bits, and a `sext` would make `i8(-1)` and `u8(255)` —
        // the same byte — hash apart while the map compares them within one
        // instantiation only. Zero-extension keeps the hash a function of the
        // bytes the equality is also over.
        HirType::I32
        | HirType::I16
        | HirType::I8
        | HirType::U32
        | HirType::U16
        | HirType::U8
        | HirType::Bool
        | HirType::Char => {
            let widened = widen_int_to_i64(cg, lowered)?;
            inline_mix_i64(cg, widened)
        }
        // User-class instances are LLVM pointers at the ABI; the
        // pointer identity IS the hash basis (same semantics as
        // an identity `hashCode` — distinct `new T(...)`
        // sites get distinct hashes even with structurally-equal
        // fields). `ptrtoint` widens to i64 ; the inline mix then
        // smears the lower bits across the full word so SwissTable
        // probing isn't pathological on the monotonic-allocation
        // case.
        HirType::User(_) => {
            let ptr_v = expect_ptr(lowered, "hash_key user-class handle lowers to a pointer")?;
            let i64_ty = cg.context.i64_type();
            let int_v = cg.ir().ptr_to_int(ptr_v, i64_ty, labels::LL_NOOP)?;
            inline_mix_i64(cg, int_v.into())
        }
        other => Err(internal_err(msg::hash_key_unsupported_ty(other))),
    }
}

/// Get-or-create one `@axle_hash_seed_* : i64` global, zero-initialised
/// at module load. The actual process-random value is written by
/// [`emit_hash_seed_init`] from `main`'s prologue.
///
/// **One key per binary, not per module.** `main` writes the key once and every
/// `hash_key` reads it; two modules each holding an `internal` copy would leave
/// one of them hashing against zero — the HashDoS guard gone, and worse, a key
/// inserted in one module unfindable from the other. The linkage therefore
/// follows the unit's [`GlobalScope`](axle_codegen_kernel::GlobalScope): a
/// single-module binary keeps `internal`, a split one gets one definition and N
/// declarations.
fn hash_seed_global<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    name: &str,
) -> Result<GlobalValue<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let scope = cg.opts.unit.shared_state;
    // The kernel refuses to hand back a same-named global of a divergent type
    // (a drift guard mirroring `get_or_declare_fn`); the `?` surfaces that as
    // a typed `CodegenError` via `From<IrError>` rather than a mistyped load.
    let g = get_or_create_global(&cg.mcg.module, name, i64_ty.into(), scope)?;
    // The kernel leaves a freshly-created global without an initializer (an
    // external declaration); install the zero initializer on that first
    // creation so the seed lands in `.bss` and is set from `main`'s prologue.
    // A pre-existing global already carries it — leave it untouched, and an
    // importing unit must stay a declaration.
    if scope.defines_storage() && g.get_initializer().is_none() {
        g.set_initializer(&i64_ty.const_zero());
    }
    Ok(g)
}

/// Materialise both seed words in the unit that owns the binary's shared state,
/// whether or not this unit hashes anything.
///
/// Same reason as the arena's [`define_shared_state`]: the owner is fixed
/// before the partition is known, and an importing unit's declaration has to
/// resolve against a definition that exists.
///
/// [`define_shared_state`]: crate::hir_codegen::alloc::arena_inline::define_shared_state
pub(in crate::hir_codegen) fn define_shared_seed(
    cg: &ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    for name in [LL_HASH_SEED_LO, LL_HASH_SEED_HI] {
        hash_seed_global(cg, name)?;
    }
    Ok(())
}

/// Load the 128-bit hash key `(k0, k1)` from the seed globals.
fn load_hash_key<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
) -> Result<(BasicValueEnum<'ctx>, BasicValueEnum<'ctx>), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let lo = cg.ir().load(
        i64_ty,
        hash_seed_global(cg, LL_HASH_SEED_LO)?.as_pointer_value(),
        labels::LL_NOOP,
    )?;
    let hi = cg.ir().load(
        i64_ty,
        hash_seed_global(cg, LL_HASH_SEED_HI)?.as_pointer_value(),
        labels::LL_NOOP,
    )?;
    Ok((lo, hi))
}

/// Emit the runtime calls that fill `@axle_hash_seed_lo/_hi` with a
/// 128-bit process-random key (two `__axle_stdlib_random_nextI64`
/// draws). Invoked from `main`'s prologue (`emit_class_registry`'s
/// sibling) so the key is set before any user statement runs.
pub(in crate::hir_codegen) fn emit_hash_seed_init(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    let i64_ty = cg.context.i64_type();
    let fn_ty = i64_ty.fn_type(&[], false);
    let symbol = stdlib_symbol::mangle(mod_path::RANDOM, fn_name::NEXT_I64);
    let func = cg.declare_runtime_fn(&symbol, fn_ty)?;
    for name in [LL_HASH_SEED_LO, LL_HASH_SEED_HI] {
        let site = cg.ir().call(func, &[], labels::LL_NOOP)?;
        let word = cg.call_basic_value(site, msg::HASH_KEY_NATIVE_NO_VALUE.to_string())?;
        let g = hash_seed_global(cg, name)?;
        cg.ir().store(g.as_pointer_value(), word)?;
    }
    Ok(())
}

/// Inline double-keyed SplitMix64 (Steele 2014): `splitmix64(x ^ k0) ^ k1`.
/// A handful of scalar ops the optimiser keeps in registers across
/// the SwissTable probe loop, with the key loads folded into the
/// function's hot prologue. The post-XOR with `k1` keeps the key
/// non-recoverable from an observed output (SplitMix64 alone is an
/// invertible bijection).
fn inline_mix_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let (k0, k1) = load_hash_key(cg)?;
    let k0 = expect_int(k0, "hash seed lo (k0) is i64")?;
    let k1 = expect_int(k1, "hash seed hi (k1) is i64")?;
    let x = expect_int(v, "hash_key integer key is i64")?;
    // SplitMix64: h = x ^ k0; mix two times; finaliser xor-shift.
    let h0 = cg.ir().xor(x, k0, labels::LL_NOOP)?;
    let c1 = cg.ir().const_u64(SPLITMIX64_MUL1);
    let s1 = cg.ir().const_u64(SPLITMIX64_SHIFT1);
    let h1 = {
        let shifted = cg.ir().right_shift(h0, s1, false, labels::LL_NOOP)?;
        let xored = cg.ir().xor(h0, shifted, labels::LL_NOOP)?;
        cg.ir().int_mul(xored, c1, labels::LL_NOOP)?
    };
    let c2 = cg.ir().const_u64(SPLITMIX64_MUL2);
    let s2 = cg.ir().const_u64(SPLITMIX64_SHIFT2);
    let h2 = {
        let shifted = cg.ir().right_shift(h1, s2, false, labels::LL_NOOP)?;
        let xored = cg.ir().xor(h1, shifted, labels::LL_NOOP)?;
        cg.ir().int_mul(xored, c2, labels::LL_NOOP)?
    };
    let s3 = cg.ir().const_u64(SPLITMIX64_SHIFT3);
    let shifted = cg.ir().right_shift(h2, s3, false, labels::LL_NOOP)?;
    let h3 = cg.ir().xor(h2, shifted, labels::LL_NOOP)?;
    // Mask the bijection's output with the independent high key so a
    // single observed hash can't be inverted back to k0.
    let keyed = cg.ir().xor(h3, k1, labels::LL_NOOP)?;
    Ok(keyed.into())
}

fn call_hash_string<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    s: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Pass the 128-bit process-random key as two trailing args so
    // pure-Axle `hashStringSeeded` keys both ends of its mix. The key
    // lives in `@axle_hash_seed_lo/_hi`, populated once by
    // `emit_hash_seed_init` at `main`'s prologue.
    //
    // Ordering invariant: any call to `hash_key` reached BEFORE
    // `main`'s prologue runs observes key=0 (HashDoS-vulnerable).
    // Holds today because Axle has no static initialisers and
    // `main` is the sole entry point ; adding either would need
    // an explicit re-init hook before this assumption stands.
    // `tools/watchdogs/check_hash_seed_before_use.sh` freezes it.
    let symbol = stdlib_symbol::mangle(mod_path::HASHING, fn_name::HASH_STRING_SEEDED);
    let i64_ty = cg.context.i64_type();
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    let fn_ty = i64_ty.fn_type(
        &[
            BasicMetadataTypeEnum::PointerType(ptr_ty),
            BasicMetadataTypeEnum::IntType(i64_ty),
            BasicMetadataTypeEnum::IntType(i64_ty),
        ],
        false,
    );
    let func = cg.declare_runtime_fn(&symbol, fn_ty)?;
    let (k0, k1) = load_hash_key(cg)?;
    let site = cg
        .ir()
        .call(func, &[s.into(), k0.into(), k1.into()], labels::LL_NOOP)?;
    cg.call_basic_value(site, msg::HASH_KEY_NATIVE_NO_VALUE.to_string())
}

fn widen_int_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let int_v = expect_int(v, "hash_key narrow integer key is an integer")?;
    let i64_ty = cg.context.i64_type();
    if int_v.get_type().get_bit_width() == 64 {
        return Ok(int_v.into());
    }
    let widened = cg.ir().int_z_extend(int_v, i64_ty, labels::LL_NOOP)?;
    Ok(widened.into())
}
