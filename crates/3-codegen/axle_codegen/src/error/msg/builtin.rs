//! Builtin / system / printf / spawn / await dispatcher diagnostics.

/// Builtin name has no entry in the system-call signature
/// table — codegen reached a builtin that sema accepted but
/// the codegen lowering doesn't know.
pub fn no_system_signature(name: impl std::fmt::Display) -> String {
    format!("no system signature for `{}`", name)
}

/// A stdlib system call (`now`, `cwd`, …) was expected to return
/// a typed scalar but the LLVM call site yielded no SSA value.
pub fn system_fn_returned_void(name: impl std::fmt::Display) -> String {
    format!("stdlib system fn `{}` returned void unexpectedly", name)
}

/// BuiltinId indexed past the `axle_hir::builtins::BUILTINS` table.
pub fn builtin_id_out_of_range(id: impl std::fmt::Display) -> String {
    format!("BuiltinId({}) not in the BUILTINS table", id)
}

/// A builtin the codegen dispatcher registers by name has no entry in
/// the `axle_hir::builtins::BUILTINS` table — a construction bug (the
/// reserved name and the L1 table drifted).
pub fn builtin_name_unregistered(name: impl std::fmt::Display) -> String {
    format!("builtin `{}` has no entry in the BUILTINS table", name)
}

/// A builtin call reached codegen with an argument count its registered
/// arity rejects. Sema's call sites enforce arity upstream, so a
/// mismatch here is a builder bug rather than a user error.
pub fn builtin_arity(id: u32, arity: axle_codegen_kernel::Arity, got: usize) -> String {
    format!(
        "BuiltinId({}) arity mismatch: {:?} does not accept {} argument(s)",
        id, arity, got
    )
}

/// `print` / `println` argument has a HIR type the printf
/// dispatcher doesn't recognise.
pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
}

/// A stdout `PrintfSpec` reached the stderr pairing with no twin in
/// `axle_common::abi::printf_spec` — the two halves of that table drifted,
/// so `eprint` has no entry point that renders this directive.
pub fn printf_spec_has_no_stderr_twin(
    symbol: impl std::fmt::Display,
    fmt: impl std::fmt::Display,
) -> String {
    format!("printf spec `{}` ({}) has no stderr twin", symbol, fmt)
}

/// `match` arm pattern variant the codegen hasn't implemented.
pub fn match_arm_pattern_unsupported(what: impl std::fmt::Display) -> String {
    format!("match arm pattern — {}", what)
}

/// `spawn` future return type is not yet handled by the
/// thread-runtime widener.
pub fn spawn_return_type_unsupported(fut_ty: impl std::fmt::Debug) -> String {
    format!("spawn return type not yet supported: {:?}", fut_ty)
}

/// `await` produced a result kind the narrower can't unpack.
pub fn await_cannot_produce(other: impl std::fmt::Debug) -> String {
    format!("await cannot yet produce {:?}", other)
}

/// `hash_key(k)` with a key type the static dispatcher can't
/// resolve to a keyed hash backend (e.g. `f64` — intentionally
/// rejected, see `builtins::hash` doc).
pub fn hash_key_unsupported_ty(ty: impl std::fmt::Debug) -> String {
    format!("hash_key: unsupported key type {:?}", ty)
}

/// `hash_key` lowering called the stdlib `hashI64` / `hashString`
/// native but the LLVM call site yielded no SSA value (extern
/// declared with the wrong return type).
pub const HASH_KEY_NATIVE_NO_VALUE: &str = "hash_key: stdlib native returned void unexpectedly";

/// `compare(a, b)` with an operand type the three-way dispatcher can't
/// order (e.g. a user class, tuple, or array — no total order defined).
pub fn compare_unsupported_ty(ty: impl std::fmt::Debug) -> String {
    format!("compare: unsupported operand type {:?}", ty)
}

/// `sortKey(x)` with an operand type that has no order-preserving radix
/// key (string / user class / tuple / array). The radix dispatch only
/// routes integer / float element types here, so a non-eligible operand
/// signals a sema↔codegen drift rather than a user error.
pub fn sort_key_unsupported_ty(ty: impl std::fmt::Debug) -> String {
    format!("sortKey: unsupported operand type {:?}", ty)
}

/// `compare` lowering called the pure-Axle `__stringCompare` but the
/// LLVM call site yielded no SSA value (extern declared with the wrong
/// return type).
pub const COMPARE_STRING_NATIVE_NO_VALUE: &str =
    "compare: stdlib __stringCompare returned void unexpectedly";

/// `__string_clone` lowering called `axle_string_clone` but the LLVM call
/// site yielded no SSA value (runtime symbol declared with the wrong return
/// type). Fatal rather than degradable: the clone *is* the element a
/// container is about to store, so there is nothing to fall back to.
pub const STRING_CLONE_NO_VALUE: &str =
    "__string_clone: axle_string_clone returned void unexpectedly";

/// `__string_clone` lowering ran with no active insert block, so its
/// fast/slow blocks have no parent function to be appended to. A builder
/// invariant, not a user error — the builtin is only reached from an
/// expression position inside a function body.
pub const STRING_CLONE_NO_INSERT_BLOCK: &str = "__string_clone: builder has no active insert block";

/// String `==` / `!=` lowering called `__stringEquals` but the LLVM
/// call site yielded no SSA value (extern declared with the wrong
/// return type).
pub const STRING_EQ_NATIVE_NO_VALUE: &str =
    "string equality: stdlib native returned void unexpectedly";

/// An ordering comparison (`<`, `<=`, `>`, `>=`) reached codegen with
/// string operands. Sema's `is_ordered` rejects strings, so this
/// signals a sema/codegen drift rather than a user error.
pub const CMP_STRINGS_ORDERED_UNSUPPORTED: &str =
    "ordering comparison on strings reached codegen (sema should reject it)";

/// `VectorBuiltin` lowering reached codegen with an unsupported
/// `(elem, op)` combination — sema's `vector_builtins` dispatch must
/// have let it through. Every legal pair is enumerated in
/// `axle_codegen::hir_codegen::vector_builtins`; new ops should add
/// their lowering there rather than hit this branch.
pub const VECTOR_BUILTIN_UNSUPPORTED_OP: &str =
    "vector_builtins: (elem, op) combination not yet lowered";

/// `VectorBuiltin` reached codegen with the wrong number of args.
/// Sema's `try_vector_method` enforces arity with E0715; if codegen
/// sees a mismatch the check was bypassed (synthesised HIR site,
/// likely).
pub const VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA: &str =
    "vector_builtins: arity mismatch leaked past sema E0715 check";

/// `shuffle`'s index argument must lower to a constant `<lanes x i32>`
/// vector for LLVM's `shufflevector`. A non-vector value here means the
/// constant-mask materialisation a `shuffle` lowering depends on did not
/// run, so codegen refuses rather than dereference a wrong value.
pub const VECTOR_SHUFFLE_MASK_NOT_VECTOR: &str =
    "vector_builtins: shuffle index mask did not lower to a constant vector";

/// A vector load / store's element alignment was rejected by inkwell —
/// would only happen if the underlying inkwell shape changed. The override
/// is required because `f32x8.load(buf, i)` takes a free element index, so
/// `&buf[i]` carries the element's alignment and not the vector's; leaving
/// LLVM's default vector alignment on it risks a SIGSEGV.
pub const VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED: &str =
    "vector_builtins: the element alignment was rejected by inkwell";

/// `VectorBuiltin` reduce/intrinsic call site produced no SSA value
/// — the intrinsic was declared with a void return type or the
/// inkwell `call_site_basic` extractor failed.
pub const VECTOR_BUILTIN_NO_BASIC_VALUE: &str =
    "vector_builtins: intrinsic call returned no basic value";

/// The vector div/mod guard's `llvm.vector.reduce.or` call produced
/// no SSA value — the intrinsic declaration drifted from `i1(<N x i1>)`.
pub const VECTOR_DIV_GUARD_NO_REDUCE_VALUE: &str =
    "vector div guard: reduce.or intrinsic returned no basic value";

/// `VectorBuiltin` lane-shape lowered through `HirTypeMapper::map`
/// produced a non-vector LLVM type — would mean `HirType::Vec`
/// itself routed somewhere other than `vec_type(lanes)`.
pub const VECTOR_BUILTIN_BAD_LANE_TYPE: &str =
    "vector_builtins: lane shape did not lower to an LLVM vector type";

/// `VectorBuiltin::Fma` received a non-float element kind.
/// Sema's `vector_builtins` dispatch rejects this with E0718; if
/// codegen sees it, the sema check was bypassed.
pub const VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA: &str =
    "vector_builtins::Fma: integer element kind leaked past sema E0718 check";

/// `cttz_iN` / `ctlz_iN` / `popcnt_iN` lowering called the LLVM
/// intrinsic but the call site yielded no SSA value — would
/// happen if the intrinsic was declared with a void return type
/// by mistake.
pub fn bit_intrinsic_no_value(intrinsic: impl std::fmt::Display) -> String {
    format!("{}: LLVM intrinsic returned void unexpectedly", intrinsic)
}

/// `cttz_iN` / `ctlz_iN` / `popcnt_iN` lowering received an operand
/// whose width doesn't match the monomorphic intrinsic. Sema's
/// implicit-widening cast brings the operand to the exact width at
/// the call site, so a mismatch here is a sema↔codegen drift —
/// surfaced rather than silently widened (a `ctlz` zext would inflate
/// the leading-zero count).
pub fn bit_intrinsic_width_mismatch(
    intrinsic: impl std::fmt::Display,
    operand_bits: u32,
    intrinsic_bits: u32,
) -> String {
    format!(
        "{}: operand width {} does not match intrinsic width {}",
        intrinsic, operand_bits, intrinsic_bits
    )
}

/// A bit-intrinsic registration row named a `(family, width)` pair the
/// lowering table has no entry for.
///
/// The row picks the LLVM symbol *and* the signature width from the same two
/// const generics, so a pair with no entry would otherwise have to pick one of
/// them by default — declaring `llvm.cttz.i16` against an `i64` signature, an
/// intrinsic LLVM only rejects at `module.verify()`, far from the row that
/// asked for it. The refusal names the pair instead.
pub fn bit_intrinsic_unknown_row(family: u8, bits: u32) -> String {
    format!("bit intrinsic: no lowering for family {family} at width i{bits}")
}

/// A faithful-libm intrinsic call (`@llvm.sqrt.f64`, …) reached
/// codegen with the wrong arity. The libm bindings sema stamps
/// `intrinsic` on are all single-`f64`, so another count is a
/// sema↔codegen drift.
pub fn float_intrinsic_arity(intrinsic: impl std::fmt::Display, got: usize) -> String {
    format!("{}: expected 1 argument, got {}", intrinsic, got)
}

/// A faithful-libm intrinsic lowering received an operand that is not
/// `f64`. Sema typed the libm binding's parameter `f64`, so a
/// non-`f64` operand here is a sema↔codegen drift — surfaced rather
/// than coerced.
pub fn float_intrinsic_operand_not_f64(intrinsic: impl std::fmt::Display) -> String {
    format!("{}: operand is not f64", intrinsic)
}

/// A faithful-libm intrinsic lowering called the LLVM intrinsic but
/// the call site yielded no SSA value — would happen only if the
/// intrinsic were declared with a void return type by mistake.
pub fn float_intrinsic_no_value(intrinsic: impl std::fmt::Display) -> String {
    format!("{}: LLVM intrinsic returned void unexpectedly", intrinsic)
}

/// `timeout` lowering needed the current basic block for its phi
/// incoming edge but the builder had no insertion point.
pub const AWAIT_TIMEOUT_NO_INSERT_BLOCK: &str = "timeout: builder has no active insert block";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_system_signature_embeds_the_builtin_name() {
        assert_eq!(no_system_signature("now"), "no system signature for `now`");
    }

    #[test]
    fn test_system_fn_returned_void_embeds_the_builtin_name() {
        assert_eq!(
            system_fn_returned_void("cwd"),
            "stdlib system fn `cwd` returned void unexpectedly"
        );
    }

    #[test]
    fn test_builtin_id_out_of_range_embeds_the_id() {
        assert_eq!(
            builtin_id_out_of_range(42),
            "BuiltinId(42) not in the BUILTINS table"
        );
    }

    #[test]
    fn test_builtin_name_unregistered_embeds_the_name() {
        assert_eq!(
            builtin_name_unregistered("frobnicate"),
            "builtin `frobnicate` has no entry in the BUILTINS table"
        );
    }

    #[test]
    fn test_builtin_arity_embeds_id_arity_and_argument_count() {
        assert_eq!(
            builtin_arity(3, axle_codegen_kernel::Arity::Exact(2), 5),
            "BuiltinId(3) arity mismatch: Exact(2) does not accept 5 argument(s)"
        );
    }

    #[test]
    fn test_print_unsupported_hir_type_embeds_debug_form() {
        assert_eq!(
            print_unsupported_hir_type(axle_hir::HirType::Bool),
            "print: unsupported HIR type Bool"
        );
    }

    #[test]
    fn test_match_arm_pattern_unsupported_embeds_what() {
        assert_eq!(
            match_arm_pattern_unsupported("nested tuple pattern"),
            "match arm pattern — nested tuple pattern"
        );
    }

    #[test]
    fn test_spawn_return_type_unsupported_embeds_debug_form() {
        assert_eq!(
            spawn_return_type_unsupported(axle_hir::HirType::Bool),
            "spawn return type not yet supported: Bool"
        );
    }

    #[test]
    fn test_await_cannot_produce_embeds_debug_form() {
        assert_eq!(
            await_cannot_produce(axle_hir::HirType::Bool),
            "await cannot yet produce Bool"
        );
    }

    #[test]
    fn test_hash_key_unsupported_ty_embeds_debug_form() {
        assert_eq!(
            hash_key_unsupported_ty(axle_hir::HirType::F64),
            "hash_key: unsupported key type F64"
        );
    }

    #[test]
    fn test_compare_unsupported_ty_embeds_debug_form() {
        assert_eq!(
            compare_unsupported_ty(axle_hir::HirType::Bool),
            "compare: unsupported operand type Bool"
        );
    }

    #[test]
    fn test_sort_key_unsupported_ty_embeds_debug_form() {
        assert_eq!(
            sort_key_unsupported_ty(axle_hir::HirType::String),
            "sortKey: unsupported operand type String"
        );
    }

    /// [`compare_unsupported_ty`] and [`sort_key_unsupported_ty`] both
    /// describe "unsupported operand type" at two different call sites
    /// (three-way compare vs radix sort key) — a search-and-replace on
    /// one must not silently make the other say the same thing, which
    /// would blur which dispatcher actually rejected the type.
    #[test]
    fn test_compare_and_sort_key_messages_are_distinct() {
        assert_ne!(
            compare_unsupported_ty(axle_hir::HirType::Bool),
            sort_key_unsupported_ty(axle_hir::HirType::Bool)
        );
    }

    #[test]
    fn test_bit_intrinsic_no_value_embeds_intrinsic_name() {
        assert_eq!(
            bit_intrinsic_no_value("cttz_i32"),
            "cttz_i32: LLVM intrinsic returned void unexpectedly"
        );
    }

    #[test]
    fn test_bit_intrinsic_width_mismatch_embeds_both_widths() {
        assert_eq!(
            bit_intrinsic_width_mismatch("ctlz_i64", 32, 64),
            "ctlz_i64: operand width 32 does not match intrinsic width 64"
        );
    }

    #[test]
    fn test_bit_intrinsic_unknown_row_embeds_the_family_and_the_width() {
        assert_eq!(
            bit_intrinsic_unknown_row(9, 16),
            "bit intrinsic: no lowering for family 9 at width i16"
        );
    }

    #[test]
    fn test_float_intrinsic_arity_embeds_the_got_count() {
        assert_eq!(
            float_intrinsic_arity("llvm.sqrt.f64", 2),
            "llvm.sqrt.f64: expected 1 argument, got 2"
        );
    }

    #[test]
    fn test_float_intrinsic_operand_not_f64_embeds_intrinsic_name() {
        assert_eq!(
            float_intrinsic_operand_not_f64("llvm.sqrt.f64"),
            "llvm.sqrt.f64: operand is not f64"
        );
    }

    #[test]
    fn test_float_intrinsic_no_value_embeds_intrinsic_name() {
        assert_eq!(
            float_intrinsic_no_value("llvm.sqrt.f64"),
            "llvm.sqrt.f64: LLVM intrinsic returned void unexpectedly"
        );
    }

    #[test]
    fn test_await_timeout_no_insert_block_const_text() {
        assert_eq!(
            AWAIT_TIMEOUT_NO_INSERT_BLOCK,
            "timeout: builder has no active insert block"
        );
    }

    /// The native-return-value diagnostics (`HASH_KEY_NATIVE_NO_VALUE`,
    /// `COMPARE_STRING_NATIVE_NO_VALUE`, `STRING_EQ_NATIVE_NO_VALUE`,
    /// `STRING_CLONE_NO_VALUE`) and `CMP_STRINGS_ORDERED_UNSUPPORTED` each
    /// name a distinct dispatcher — collapsing any pair to the same text would
    /// blur which stdlib call site actually failed in a bug report.
    #[test]
    fn test_native_call_site_consts_are_pairwise_distinct() {
        let consts = [
            HASH_KEY_NATIVE_NO_VALUE,
            COMPARE_STRING_NATIVE_NO_VALUE,
            STRING_EQ_NATIVE_NO_VALUE,
            STRING_CLONE_NO_VALUE,
            CMP_STRINGS_ORDERED_UNSUPPORTED,
        ];
        for i in 0..consts.len() {
            for j in (i + 1)..consts.len() {
                assert_ne!(consts[i], consts[j], "consts at {i} and {j} collide");
            }
        }
    }

    /// The eight `VECTOR_BUILTIN_*` / `VECTOR_SHUFFLE_*` / `VECTOR_DIV_*`
    /// consts each diagnose a distinct sema↔codegen drift in the vector
    /// pipeline — pairwise distinctness is what makes each one point a
    /// bug report at the right lowering site instead of a generic
    /// "something about vectors broke".
    #[test]
    fn test_vector_builtin_consts_are_pairwise_distinct() {
        let consts = [
            VECTOR_BUILTIN_UNSUPPORTED_OP,
            VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA,
            VECTOR_SHUFFLE_MASK_NOT_VECTOR,
            VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED,
            VECTOR_BUILTIN_NO_BASIC_VALUE,
            VECTOR_DIV_GUARD_NO_REDUCE_VALUE,
            VECTOR_BUILTIN_BAD_LANE_TYPE,
            VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA,
        ];
        for i in 0..consts.len() {
            for j in (i + 1)..consts.len() {
                assert_ne!(consts[i], consts[j], "consts at {i} and {j} collide");
            }
        }
    }
}
