//! `hash_key(k) : i64` — static dispatch from a generic key's
//! type to the right hash backend.
//!
//! Dispatched here rather than in sema so monomorphisation stays oblivious: it
//! clones the generic body verbatim and the call resolves on `args[0].ty`,
//! concrete after instantiation.
//!
//! Backend selection:
//!
//! | arg type                         | lowering                                          |
//! |----------------------------------|---------------------------------------------------|
//! | `string`                         | `__axle_stdlib_hashing_hashStringSeeded(s, k0, k1)` |
//! | `i64` / `u64`                     | inline double-keyed SplitMix64                    |
//! | `i8..i32` / `u8..u32` / `bool` / `char` | zext to i64 → inline double-keyed SplitMix64 |
//! | `User(_)` (enum)                 | tag → zext to i64 → inline double-keyed SplitMix64 |
//! | `User(_)` / trait object         | ptrtoint to i64 → inline double-keyed SplitMix64  |
//!
//! Integer keys inline `splitmix64(x ^ k0) ^ k1` so the SwissTable probe loop
//! keeps the hash state in registers with no FFI hop. The post-XOR with `k1`
//! makes the keying non-recoverable: SplitMix64 is a public bijection, so one
//! observed `splitmix64(x ^ k0)` would leak `k0`.
//!
//! The key is a 128-bit OS-CSPRNG seed in two globals, `@axle_hash_seed_lo`
//! (`k0`) and `@axle_hash_seed_hi` (`k1`), written once in `main`'s prologue
//! from two `__axle_stdlib_random_nextI64` draws.
//!
//! **Write-once is a concurrency claim too.** Both globals are plain
//! non-atomic `i64`s, and every thread that hashes loads them. That is a data
//! race unless the single write is ordered before every reader exists — which
//! it is: the prologue runs before the first user statement, so it precedes
//! any `spawn`, and thread creation carries the happens-before edge. A re-seed
//! at any later point, or a second writer, would make the globals shared
//! mutable state and require them to become atomic.
//!
//! String keys route through the pure-Axle `hashStringSeeded`
//! (`axle_stdlib/axle/text/hashing.axle`), SipHash-1-3 over the byte buffer; its
//! body inlines `__string_word_at` / `__string_byte_at` / `__string_byte_len`
//! (`builtins::strings`), so the hot loop has no FFI hop.
//!
//! `f64` / `f32` keys are rejected: NaN equality and precision-as-identity are
//! footguns.
//!
//! `hashString(s)` — the content hash documented stable across runs —
//! calls `hashStringSeeded` directly rather than through this builtin, so
//! only `hash_key` reaches the seeded path.

use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
use axle_common::hashing::{
    SPLITMIX64_MUL1, SPLITMIX64_MUL2, SPLITMIX64_SHIFT1, SPLITMIX64_SHIFT2, SPLITMIX64_SHIFT3,
};
use axle_common::IntBits;
use axle_hir::{HirExpr, HirType};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::{Addr, Int, Value};
use axle_codegen_llvm_kernel::{downcast, module};

use super::widen::Widening;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::invariant_md;
use crate::hir_codegen::types::nullable;
use crate::hir_codegen::{aggregates, read};
use crate::labels::{self, LL_HASH_SEED_HI, LL_HASH_SEED_LO};

pub(super) fn lower_hash_key<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // The ABI representation is the same under the ownership wrappers sema
    // attaches to user-class bindings, so dispatch on the peeled type.
    let arg_ty = args[0].ty.peel_ownership();
    let lowered = cg.lower_expr(&args[0])?;
    match arg_ty {
        HirType::String => call_hash_string(cg, lowered),
        HirType::I64 | HirType::U64 => {
            let key =
                downcast::expect_int(lowered, msg::HASH_KEY_I64_OPERAND_LOWERS_TO_AN_INTEGER)?;
            inline_mix_i64(cg, key)
        }

        // Every narrow key widens by `zext`, signed or not: the hash is over
        // the key's bits, so `i8(-1)` and `u8(255)` — one byte — must hash
        // alike, matching the equality. A `sext` would split them apart.
        HirType::I32
        | HirType::I16
        | HirType::I8
        | HirType::U32
        | HirType::U16
        | HirType::U8
        | HirType::Bool
        | HirType::Char => {
            let narrow =
                downcast::expect_int(lowered, msg::HASH_KEY_NARROW_INTEGER_KEY_IS_AN_INTEGER)?;
            mix_zero_extended(cg, narrow)
        }

        // An enum is its tag: it hashes by the tag, as `==` compares it, so two
        // equal values hash alike whatever payload they carry.
        HirType::User(_) if read::layout::is_user_enum(cg, arg_ty) => {
            let tag = downcast::expect_int(
                aggregates::unwrap_enum_tag(cg, lowered)?,
                msg::HASH_KEY_ENUM_TAG_IS_AN_INTEGER,
            )?;
            mix_zero_extended(cg, tag)
        }

        // `C | null` is the object's address with `null` as the zero address.
        HirType::Nullable(_) if nullable::is_nullable_object(cg, arg_ty) => {
            hash_address(cg, lowered)
        }
        HirType::User(_) | HirType::TraitObject { .. } => hash_address(cg, lowered),

        // Floats are refused by design (NaN equality, precision as identity);
        // every other variant is named so a new `HirType` forces a decision here.
        HirType::F32
        | HirType::F64
        | HirType::Unit
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        // `peel_ownership` already took the window off, so a bounded slot type
        // cannot arrive here.
        | HirType::Bounded { .. }
        | HirType::Error => Err(internal_err(msg::hash_key_unsupported_ty(arg_ty))),
    }
}

/// Widen a narrow key by `zext` and mix it: the hash is over the key's bits, so
/// a `sext` would hash apart values that compare equal.
fn mix_zero_extended<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    narrow: Int<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let widened = Widening {
        target: IntBits::B64,
        signedness: Signedness::Unsigned,
        label: labels::LL_HASH_KEY_WIDE,
    }
    .apply_to_int(cg, narrow)?;
    inline_mix_i64(cg, widened)
}

/// Hash an object's address: pointer identity IS the hash basis, so distinct
/// sites hash apart even with equal fields. `ptrtoint` widens to i64 and the
/// mix smears the low bits so monotonic addresses spread. A trait-typed value is
/// the same pointer, whatever contract it is viewed through.
fn hash_address<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    lowered: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr_v = downcast::expect_ptr(lowered, msg::HASH_KEY_USER_CLASS_HANDLE_LOWERS_TO_A_POINTER)?;
    let i64_ty = cg.types().int(IntBits::B64);
    let int_v = cg
        .ir()
        .ptr_to_int(ptr_v, i64_ty, labels::LL_HASH_KEY_ADDR)?;
    inline_mix_i64(cg, int_v)
}

/// Get-or-create one `@axle_hash_seed_* : i64` global, zero-initialised
/// at module load. The actual process-random value is written by
/// [`emit_hash_seed_init`] from `main`'s prologue.
///
/// **One key per binary, not per module.** `main` writes the key once and every
/// `hash_key` reads it; two modules each holding an `internal` copy would leave
/// one of them hashing against zero — the HashDoS guard gone, and worse, a key
/// inserted in one module unfindable from the other. The linkage therefore
/// follows the unit's [`GlobalScope`](axle_codegen_llvm_kernel::module::GlobalScope): a
/// single-module binary keeps `internal`, a split one gets one definition and N
/// declarations.
fn hash_seed_global<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    name: &str,
) -> Result<Addr<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let scope = cg.opts.unit.shared_state;
    // The kernel refuses to hand back a same-named global of a divergent type
    // (a drift guard mirroring `get_or_declare_fn`); the `?` surfaces that as
    // a typed `CodegenError` via `From<IrError>` rather than a mistyped load.
    let g = module::get_or_create_global(&cg.mcg.module, name, i64_ty, scope)?;
    // The kernel leaves a fresh global uninitialised (a declaration); install
    // the zero initializer on first creation so the seed lands in `.bss` and is
    // set from `main`'s prologue. An importing unit stays a declaration.
    if scope.defines_storage() && g.initializer().is_none() {
        g.set_initializer(i64_ty.const_zero());
    }
    Ok(Addr::assume(g.address(), i64_ty))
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
///
/// The prologue stores the seed once, before any hash site can run — the
/// ordering `check_hash_seed_before_use.sh` freezes — and nothing re-stores
/// either global.
///
/// The prologue store and both loads carry the same `!invariant.group`, so LLVM
/// may answer a load from the store and hoist it across calls that may write
/// other memory, without claiming the location was never written.
fn load_hash_key<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
) -> Result<(Value<'ctx>, Value<'ctx>), CodegenError> {
    let lo = cg.ir().load_at(
        hash_seed_global(cg, LL_HASH_SEED_LO)?,
        labels::LL_HASH_SEED_LO_LOAD,
    )?;
    cg.attach_invariant_group(lo, invariant_md::HASH_SEED_GROUP)?;
    let hi = cg.ir().load_at(
        hash_seed_global(cg, LL_HASH_SEED_HI)?,
        labels::LL_HASH_SEED_HI_LOAD,
    )?;
    cg.attach_invariant_group(hi, invariant_md::HASH_SEED_GROUP)?;
    Ok((lo, hi))
}

/// Fill `@axle_hash_seed_lo/_hi` from two `__axle_stdlib_random_nextI64` draws,
/// from `main`'s prologue so the key is set before any user statement runs —
/// the ordering [`call_hash_string`] documents.
pub(in crate::hir_codegen) fn emit_hash_seed_init(
    cg: &mut ProgramCodegen,
) -> Result<(), CodegenError> {
    for name in [LL_HASH_SEED_LO, LL_HASH_SEED_HI] {
        let word =
            call_stdlib_returning_i64(cg, mod_path::RANDOM, fn_name::NEXT_I64, CallArgs::new())?;
        let g = hash_seed_global(cg, name)?;
        let store = cg.ir().store_at(g, word)?;
        cg.attach_invariant_store_group(store, invariant_md::HASH_SEED_GROUP)?;
    }
    Ok(())
}

/// Declare and call a pure-Axle stdlib helper that answers with an `i64`,
/// addressed by module path and function name.
///
/// **The signature is stated here, not read from a table.** A mangled stdlib
/// name has no `abi::runtime_fn` row — [`ProgramCodegen::declare_shaped_fn`] is
/// the door for exactly that family — so nothing mechanically ties the shape
/// this states to the `.axle` definition the linker resolves it against. Both
/// of this module's stdlib callees come through here, so the shape is stated
/// once rather than once per call site, and a divergence is one place to look
/// rather than two.
fn call_stdlib_returning_i64<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    module_path: &str,
    function: &str,
    args: CallArgs<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let symbol = stdlib_symbol::mangle(module_path, function);
    let i64_ty = cg.types().int(IntBits::B64);
    let signature = args.fn_type(i64_ty)?;
    let func = cg.declare_shaped_fn(&symbol, signature)?;
    let site = cg.ir().call(func, &args, labels::LL_HASH_STDLIB_CALL)?;
    cg.call_basic_value(site, msg::HASH_KEY_NATIVE_NO_VALUE)
}

/// The integer-key backend of the module table: SplitMix64 (Steele 2014)
/// inlined so its handful of scalar ops stay in registers across the SwissTable
/// probe loop rather than crossing an FFI boundary per call.
fn inline_mix_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    x: Int<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let (k0, k1) = load_hash_key(cg)?;
    let k0 = downcast::expect_int(k0, msg::HASH_SEED_LO_K0_IS_I64)?;
    let k1 = downcast::expect_int(k1, msg::HASH_SEED_HI_K1_IS_I64)?;
    let h0 = cg.ir().xor(x, k0, labels::LL_HASH_MIX_SEEDED)?;
    let h1 = splitmix_round(cg, h0, SPLITMIX64_SHIFT1, SPLITMIX64_MUL1)?;
    let h2 = splitmix_round(cg, h1, SPLITMIX64_SHIFT2, SPLITMIX64_MUL2)?;
    let s3 = cg.ir().const_u64(SPLITMIX64_SHIFT3);
    let shifted = cg
        .ir()
        .right_shift(h2, s3, Signedness::Unsigned, labels::LL_HASH_MIX_SHIFT)?;
    let h3 = cg.ir().xor(h2, shifted, labels::LL_HASH_MIX_XOR)?;
    // The independent high key masks the bijection's output, so one observed
    // hash cannot be inverted back to k0.
    let keyed = cg.ir().xor(h3, k1, labels::LL_HASH_MIX_KEYED)?;
    Ok(keyed.into())
}

/// One SplitMix64 round: `(h ^ (h >> shift)) * multiplier`.
fn splitmix_round<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    h: Int<'ctx>,
    shift: u64,
    multiplier: u64,
) -> Result<Int<'ctx>, CodegenError> {
    let shift = cg.ir().const_u64(shift);
    let multiplier = cg.ir().const_u64(multiplier);
    let shifted = cg
        .ir()
        .right_shift(h, shift, Signedness::Unsigned, labels::LL_HASH_MIX_SHIFT)?;
    let xored = cg.ir().xor(h, shifted, labels::LL_HASH_MIX_XOR)?;
    Ok(cg
        .ir()
        .int_mul(xored, multiplier, labels::LL_HASH_MIX_MUL)?)
}

/// `hash_key(string)` → `__axle_stdlib_hashing_hashStringSeeded(s, k0, k1)`.
///
/// The one site that could take an AES-NI path, and does not: the aHash family
/// has no security proof, the branch would be codegen-only (the stdlib blob is
/// merged whole), and AES-NI needs its own `cpuid` bit outside the
/// `x86-64-v{2,3,4}` levels `Target` names.
///
/// Ordering invariant: passing the key needs it populated, and a call reached
/// before `main`'s prologue observes key=0 (HashDoS-vulnerable). It holds
/// because Axle has no static initialisers and `main` is the sole entry point.
/// `tools/watchdogs/check_hash_seed_before_use.sh` freezes it.
fn call_hash_string<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    s: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    // The key travels as two trailing args so the Axle body keys both ends of
    // its mix; `load_hash_key` reads `@axle_hash_seed_lo/_hi`, written once by
    // `emit_hash_seed_init` at `main`'s prologue.
    let (k0, k1) = load_hash_key(cg)?;
    let args = CallArgs::new().and(s).and(k0).and(k1);
    call_stdlib_returning_i64(cg, mod_path::HASHING, fn_name::HASH_STRING_SEEDED, args)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        builtins, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
        HirNodeId, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, ParamId,
    };

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::error::{msg, CodegenError};
    use crate::hir_codegen::compile_hir_to_module;
    use crate::labels::{LL_HASH_SEED_HI, LL_HASH_SEED_LO};

    /// The parameter `id` of type `ty` and the expression that reads it.
    fn param(id: u32, ty: HirType) -> (HirParameter, HirExpr) {
        let parameter = HirParameter {
            id: ParamId::new(id),
            name: format!("p{id}"),
            ty: ty.clone(),
            ownership: OwnershipKind::Borrowed,
            ..Default::default()
        };
        let read = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Param(ParamId::new(id)),
        );
        (parameter, read)
    }

    /// Pushes `fn probe(params) : i64 { return hash_key(key); }` into `hir`.
    fn push_hash_probe(hir: &mut HirProgram, params: Vec<HirParameter>, key: HirExpr) {
        let hash = builtins::id_for(fn_name::HASH_KEY).expect("hash_key is a builtin");
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(hash),
                args: vec![key],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let probe = HirFunction {
            name: "probe".into(),
            params,
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        };
        hir.push_function(probe);
    }

    /// The probe over a single `ty` parameter, keyed by that parameter.
    fn single_key_program(ty: HirType) -> HirProgram {
        let (parameter, key) = param(0, ty);
        let mut hir = HirProgram::new();
        push_hash_probe(&mut hir, vec![parameter], key);
        hir
    }

    fn ir_of(hir: &HirProgram) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        module.ir_text()
    }

    /// The symbol a string key is hashed through.
    fn seeded_string_hash_symbol() -> String {
        stdlib_symbol::mangle(mod_path::HASHING, fn_name::HASH_STRING_SEEDED)
    }

    /// The number of `call` instructions of `ir` that name `callee`.
    fn call_count(ir: &str, callee: &str) -> usize {
        ir.lines()
            .filter(|line| line.contains(" call ") && line.contains(callee))
            .count()
    }

    /// The number of loads of the seed word `global`.
    fn seed_load_count(ir: &str, global: &str) -> usize {
        let needle = format!("load i64, ptr @{global}");
        ir.lines().filter(|line| line.contains(&needle)).count()
    }

    /// An integer key is mixed inline with the seed words, so the table never
    /// pays an FFI hop for it.
    #[test]
    fn test_hash_key_i64_key_mixes_inline_without_calling_the_string_hash() {
        let ir = ir_of(&single_key_program(HirType::I64));
        assert_eq!(
            call_count(&ir, &seeded_string_hash_symbol()),
            0,
            "IR was:\n{ir}",
        );
    }

    /// Each seed word is read once, by the one key that needs it.
    #[test]
    fn test_hash_key_i64_key_loads_both_seed_words_once() {
        let ir = ir_of(&single_key_program(HirType::I64));
        assert_eq!(seed_load_count(&ir, LL_HASH_SEED_LO), 1, "IR was:\n{ir}");
        assert_eq!(seed_load_count(&ir, LL_HASH_SEED_HI), 1, "IR was:\n{ir}");
    }

    /// A string key goes through the seeded hash, called exactly once.
    #[test]
    fn test_hash_key_string_key_calls_the_seeded_string_hash_once() {
        let ir = ir_of(&single_key_program(HirType::String));
        assert_eq!(
            call_count(&ir, &seeded_string_hash_symbol()),
            1,
            "IR was:\n{ir}",
        );
    }

    /// An `i8` key widens by zero-extension: the hash is over the key's bits, so
    /// `i8(-1)` and `u8(255)` must hash alike.
    #[test]
    fn test_hash_key_i8_key_zero_extends_before_mixing() {
        let ir = ir_of(&single_key_program(HirType::I8));
        assert!(ir.contains("zext i8"), "IR was:\n{ir}");
        assert!(!ir.contains("sext i8"), "IR was:\n{ir}");
    }

    /// An `i32` key widens the same way as the narrow keys beside it.
    #[test]
    fn test_hash_key_i32_key_zero_extends_before_mixing() {
        let ir = ir_of(&single_key_program(HirType::I32));
        assert!(ir.contains("zext i32"), "IR was:\n{ir}");
        assert!(!ir.contains("sext i32"), "IR was:\n{ir}");
    }

    /// A class handle hashes its address: pointer identity is the key, so the
    /// address is converted to an integer before the mix.
    #[test]
    fn test_hash_key_class_handle_hashes_the_object_address() {
        let mut hir = HirProgram::new();
        let class = hir.add_type(HirTypeDef::Class {
            name: "C".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        let handle = HirType::HeapOwned(Box::new(HirType::User(class)));
        let (parameter, key) = param(0, handle);
        push_hash_probe(&mut hir, vec![parameter], key);
        let ir = ir_of(&hir);
        assert!(ir.contains("ptrtoint"), "IR was:\n{ir}");
    }

    /// A float key is refused, naming its type: NaN is not equal to itself, so
    /// hashing it would break the table's equality.
    #[test]
    fn test_hash_key_float_key_is_refused_naming_the_type() {
        let mut hir = HirProgram::new();
        let (parameter, key) = param(0, HirType::F32);
        push_hash_probe(&mut hir, vec![parameter], key);
        let ctx = Context::new();
        let errors =
            compile_hir_to_module(&hir, &ctx, "t").expect_err("a float key must be refused");
        let expected = msg::hash_key_unsupported_ty(&HirType::F32);
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if *message == expected
            )),
            "got {errors:?}",
        );
    }

    /// The seed words are defined zero-initialised in the owning unit, so the
    /// prologue's store lands in storage that exists.
    #[test]
    fn test_hash_seed_words_are_defined_zeroed_in_the_owning_unit() {
        let ir = ir_of(&single_key_program(HirType::I64));
        for global in [LL_HASH_SEED_LO, LL_HASH_SEED_HI] {
            let prefix = format!("@{global} =");
            let definition = ir
                .lines()
                .find(|line| line.starts_with(prefix.as_str()))
                .expect("the seed word is defined");
            assert!(definition.contains("global i64 0"), "IR was:\n{ir}");
        }
    }
}
