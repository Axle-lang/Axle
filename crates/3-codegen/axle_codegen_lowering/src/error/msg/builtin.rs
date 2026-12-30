//! Builtin / system / printf / spawn / await dispatcher diagnostics.

use std::fmt::{Debug, Display};

use axle_hir_core::ids::BuiltinId;

use axle_codegen_kernel::dispatch::Arity;
use axle_codegen_llvm_kernel::types::FloatBits;

/// BuiltinId indexed past the `axle_hir_core::tables::builtins::BUILTINS` table.
pub fn builtin_id_out_of_range(id: impl Display) -> String {
    format!("BuiltinId({}) not in the BUILTINS table", id)
}

/// A word access reached its lowering without the buffer, index and length
/// its row declares — the arity the dispatcher checked before routing it.
pub const WORD_ACCESS_WITHOUT_ITS_OPERANDS: &str =
    "a word access carries its buffer, index and length, and a store its value";

/// A codegen builtin registry row names a builtin no entry of the L1
/// `BUILTINS` table carries: the reserved constant and the spec drifted
/// apart, so the row has no id to dispatch on.
pub fn builtin_registry_name_unknown(name: impl Display) -> String {
    format!("codegen builtin registry names `{name}`, absent from the BUILTINS table")
}

/// A builtin id resolved from `BUILTINS::id_for` has no arity in the same
/// table — an entry whose id and arity disagreed, which the table cannot
/// produce without drifting from itself.
pub fn builtin_spec_missing_arity(id: impl Display) -> String {
    format!("BUILTINS entry for BuiltinId({}) carries no arity", id)
}

/// A builtin call reached codegen with an argument count its registered
/// arity rejects. Sema's call sites enforce arity upstream, so a
/// mismatch here is a builder bug rather than a user error.
pub fn builtin_arity(id: BuiltinId, arity: Arity, got: usize) -> String {
    format!(
        "BuiltinId({}) arity mismatch: {:?} does not accept {} argument(s)",
        id, arity, got
    )
}

/// `print` / `println` argument has a HIR type the printf
/// dispatcher doesn't recognise.
pub fn print_unsupported_hir_type(ty: impl Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
}

/// A stdout `PrintfSpec` reached the stderr pairing with no twin in
/// `axle_common::abi::printf_spec` — the two halves of that table drifted,
/// so `eprint` has no entry point that renders this directive.
pub fn printf_spec_has_no_stderr_twin(symbol: impl Display, fmt: impl Display) -> String {
    format!("printf spec `{}` ({}) has no stderr twin", symbol, fmt)
}

/// `match` arm pattern variant the codegen hasn't implemented.
pub fn match_arm_pattern_unsupported(what: impl Display) -> String {
    format!("match arm pattern — {}", what)
}

/// `await` produced a result kind the narrower can't unpack.
pub fn await_cannot_produce(other: impl Debug) -> String {
    format!("await cannot produce {:?}", other)
}

/// `hash_key(k)` with a key type the static dispatcher can't
/// resolve to a keyed hash backend (e.g. `f64` — intentionally
/// rejected, see `builtins::hash` doc).
pub fn hash_key_unsupported_ty(ty: impl Debug) -> String {
    format!("hash_key: unsupported key type {:?}", ty)
}

/// `hash_key` lowering called the stdlib `hashI64` / `hashString`
/// native but the LLVM call site yielded no SSA value (extern
/// declared with the wrong return type).
pub const HASH_KEY_NATIVE_NO_VALUE: &str = "hash_key: stdlib native returned void unexpectedly";

/// `compare(a, b)` with an operand type the three-way dispatcher can't
/// order (e.g. a user class, tuple, or array — no total order defined).
pub fn compare_unsupported_ty(ty: impl Debug) -> String {
    format!("compare: unsupported operand type {:?}", ty)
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

/// A vector load / store's element alignment was rejected by LLVM — it takes
/// one only on an instruction that carries a memory operand. The override is
/// required because `f32x8::load(buf, i)` takes a free element index, so
/// `&buf[i]` carries the element's alignment and not the vector's; leaving
/// LLVM's default vector alignment on it risks a SIGSEGV.
pub const VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED: &str =
    "vector_builtins: the element alignment was rejected by LLVM";

/// `VectorBuiltin` reduce/intrinsic call site produced no SSA value
/// — the intrinsic was declared with a void return type, so the call names
/// nothing `call_site_basic` could answer with.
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

/// A gather reached codegen with no constant element count on its call: the
/// rewrite that mints it seeds one, and the lane guards compare against it.
pub const GATHER_BUFFER_COUNT_NOT_CONSTANT: &str =
    "vector_builtins: a gather carries no constant element count to guard its lanes against";

/// An interleaved load names a record narrower than two elements, or a member
/// the record does not hold: the rewrite that mints it validates both.
pub const INTERLEAVED_MEMBER_OUTSIDE_RECORD: &str =
    "vector_builtins: an interleaved load names a member outside its record";

/// The records of an interleaved load span more lanes than a vector type counts.
pub const INTERLEAVED_RECORDS_TOO_WIDE: &str =
    "vector_builtins: an interleaved load spans more lanes than a vector holds";

/// A lane address of a raw-address gather lowered to something other than an
/// integer: the rewrite that mints the op admits `i64` addresses only.
pub const GATHER_RAW_ADDRESS_NOT_AN_INTEGER: &str =
    "vector_builtins: a raw-address gather lane address is not an integer";

/// The vector of lane addresses a gather reads through could not be formed.
pub const GATHER_ADDRESS_VECTOR_UNBUILDABLE: &str =
    "vector_builtins: the lane addresses of a gather do not form a pointer vector";

/// `VectorBuiltin::Fma` received a non-float element kind.
/// Sema's `vector_builtins` dispatch rejects this with E0718; if
/// codegen sees it, the sema check was bypassed.
pub const VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA: &str =
    "vector_builtins::Fma: integer element kind leaked past sema E0718 check";

/// A bitwise or shift operator reached codegen on float-lane vectors. Sema's
/// bitwise rule rejects that pair with E0001; LLVM's `and` / `shl` have no
/// float form, so emitting one would be invalid IR rather than a wrong answer.
pub const VECTOR_BIT_FLOAT_LANES_LEAKED_PAST_SEMA: &str =
    "vector bitwise operator: float lanes leaked past sema's E0001 check";

/// `cttz_iN` / `ctlz_iN` / `popcnt_iN` lowering called the LLVM
/// intrinsic but the call site yielded no SSA value — would
/// happen if the intrinsic was declared with a void return type
/// by mistake.
pub fn bit_intrinsic_no_value(intrinsic: impl Display) -> String {
    format!("{}: LLVM intrinsic returned void unexpectedly", intrinsic)
}

/// `cttz_iN` / `ctlz_iN` / `popcnt_iN` lowering received an operand
/// whose width doesn't match the monomorphic intrinsic. Sema's
/// implicit-widening cast brings the operand to the exact width at
/// the call site, so a mismatch here is a sema↔codegen drift —
/// surfaced rather than silently widened (a `ctlz` zext would inflate
/// the leading-zero count).
pub fn bit_intrinsic_width_mismatch(
    intrinsic: impl Display,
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
///
/// `stem` is the family's LLVM name where the caller has one — the common
/// failure is a *known* family at a width the table does not carry, and
/// `llvm.cttz` is what the reader already recognises. `None` says the family
/// constant is itself the thing no row declares, and the bare number is then
/// the whole of what there is to report.
pub fn bit_intrinsic_unknown_row(stem: Option<&str>, family: u8, bits: u32) -> String {
    match stem {
        Some(stem) => format!("bit intrinsic: no lowering for {stem} at width i{bits}"),
        None => format!("bit intrinsic: no family named {family}, asked at width i{bits}"),
    }
}

/// A faithful-libm intrinsic call (`@llvm.sqrt.f64`, …) reached
/// codegen with the wrong arity. The libm bindings sema stamps
/// `intrinsic` on are all single-`f64`, so another count is a
/// sema↔codegen drift.
pub fn float_intrinsic_arity(intrinsic: impl Display, got: usize) -> String {
    format!("{}: expected 1 argument, got {}", intrinsic, got)
}

/// A faithful-libm intrinsic lowering received an operand that is not
/// `f<float_bits>`. Sema typed the libm binding's parameter at the width the
/// stamped intrinsic computes in, so another width here is a sema↔codegen
/// drift — surfaced rather than coerced.
pub fn float_intrinsic_operand_width_mismatch(
    intrinsic: impl Display,
    expected: FloatBits,
) -> String {
    format!("{}: operand is not f{}", intrinsic, expected.bits())
}

/// A faithful-libm intrinsic lowering called the LLVM intrinsic but
/// the call site yielded no SSA value — would happen only if the
/// intrinsic were declared with a void return type by mistake.
pub fn float_intrinsic_no_value(intrinsic: impl Display) -> String {
    format!("{}: LLVM intrinsic returned void unexpectedly", intrinsic)
}

/// An atomic-cell operand is not an integer. The methods take `i32`, `i64` or
/// `bool` operands and a handle, so another kind is a sema↔codegen drift.
pub const ATOMIC_OPERAND_NOT_INT: &str = "atomic operation: an operand is not an integer";

/// An atomic-cell lowering reached codegen with the wrong argument count.
pub fn atomic_arity(atomic: impl Debug, expected: usize, got: usize) -> String {
    format!(
        "atomic operation {:?}: expected {} arguments, got {}",
        atomic, expected, got
    )
}

/// The receiver of an atomic-cell method is not the 64-bit handle word.
pub fn atomic_handle_not_word(atomic: impl Debug) -> String {
    format!(
        "atomic operation {:?}: the receiver is not an i64 handle",
        atomic
    )
}

/// An operand of an atomic-cell method is not as wide as the cell's value.
pub fn atomic_operand_width(atomic: impl Debug) -> String {
    format!(
        "atomic operation {:?}: an operand is not as wide as the cell",
        atomic
    )
}

/// The stamp pairs a cell with an operation it does not have — a flag has no
/// counter step and no exchange.
pub fn atomic_pairing_unsupported(atomic: impl Debug) -> String {
    format!(
        "atomic operation {:?}: the cell has no such operation",
        atomic
    )
}

/// `main`'s `(name_ptr, class_id)` rows could not be assembled into one
/// constant array — a row's struct type and the array's element type disagree.
pub const EXCEPTION_CLASS_TABLE_NOT_CONSTANT: &str =
    "main prologue: the exception-class rows do not form a constant array";

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::HirType;

    use super::*;

    #[test]
    fn test_builtin_id_out_of_range_embeds_the_id() {
        assert_eq!(
            builtin_id_out_of_range(42),
            "BuiltinId(42) not in the BUILTINS table"
        );
    }

    #[test]
    fn test_builtin_arity_embeds_id_arity_and_argument_count() {
        assert_eq!(
            builtin_arity(BuiltinId::new(3), Arity::Exact(2), 5),
            "BuiltinId(3) arity mismatch: Exact(2) does not accept 5 argument(s)"
        );
    }

    #[test]
    fn test_print_unsupported_hir_type_embeds_debug_form() {
        assert_eq!(
            print_unsupported_hir_type(HirType::Bool),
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
    fn test_await_cannot_produce_embeds_debug_form() {
        assert_eq!(
            await_cannot_produce(HirType::Bool),
            "await cannot produce Bool"
        );
    }

    #[test]
    fn test_hash_key_unsupported_ty_embeds_debug_form() {
        assert_eq!(
            hash_key_unsupported_ty(HirType::F64),
            "hash_key: unsupported key type F64"
        );
    }

    #[test]
    fn test_compare_unsupported_ty_embeds_debug_form() {
        assert_eq!(
            compare_unsupported_ty(HirType::Bool),
            "compare: unsupported operand type Bool"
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

    /// A family the caller could name is reported by its LLVM stem: the common
    /// failure is a known family at a width no row carries, and the number
    /// alone would send the reader to count constants in `builtins::bits`.
    #[test]
    fn test_bit_intrinsic_unknown_row_names_the_family_it_could_not_lower() {
        assert_eq!(
            bit_intrinsic_unknown_row(Some("llvm.cttz"), 0, 16),
            "bit intrinsic: no lowering for llvm.cttz at width i16"
        );
    }

    /// A family constant no row declares has no stem to print, and the refusal
    /// is about that constant rather than about a width.
    #[test]
    fn test_bit_intrinsic_unknown_row_reports_an_unnamed_family_as_the_fault() {
        assert_eq!(
            bit_intrinsic_unknown_row(None, 9, 16),
            "bit intrinsic: no family named 9, asked at width i16"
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
    fn test_float_intrinsic_operand_width_mismatch_embeds_name_and_width() {
        assert_eq!(
            float_intrinsic_operand_width_mismatch("llvm.sqrt.f64", FloatBits::B64),
            "llvm.sqrt.f64: operand is not f64"
        );
        assert_eq!(
            float_intrinsic_operand_width_mismatch("llvm.floor.f32", FloatBits::B32),
            "llvm.floor.f32: operand is not f32"
        );
    }

    #[test]
    fn test_float_intrinsic_no_value_embeds_intrinsic_name() {
        assert_eq!(
            float_intrinsic_no_value("llvm.sqrt.f64"),
            "llvm.sqrt.f64: LLVM intrinsic returned void unexpectedly"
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

    /// The `VECTOR_BUILTIN_*` / `VECTOR_SHUFFLE_*` / `VECTOR_DIV_*` /
    /// `VECTOR_BIT_*` consts each diagnose a distinct sema↔codegen drift in the vector
    /// pipeline — pairwise distinctness is what makes each one point a
    /// bug report at the right lowering site instead of a generic
    /// "something about vectors broke".
    #[test]
    fn test_vector_builtin_consts_are_pairwise_distinct() {
        let consts = [
            VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA,
            VECTOR_SHUFFLE_MASK_NOT_VECTOR,
            VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED,
            VECTOR_BUILTIN_NO_BASIC_VALUE,
            VECTOR_DIV_GUARD_NO_REDUCE_VALUE,
            VECTOR_BUILTIN_BAD_LANE_TYPE,
            VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA,
            VECTOR_BIT_FLOAT_LANES_LEAKED_PAST_SEMA,
        ];
        for i in 0..consts.len() {
            for j in (i + 1)..consts.len() {
                assert_ne!(consts[i], consts[j], "consts at {i} and {j} collide");
            }
        }
    }
}
