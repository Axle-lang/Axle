//! Invariants of the statement and expression forms that carry control:
//! `if`, loops, `match` and its patterns, compound assignment, `inc`/`dec`.
//!
//! Two kinds live here and read alike. Most are sema gates a program slipped
//! past — `f &= g`, a float for-of range, an ordered comparison on pointers —
//! where a diagnostic exists upstream and reaching codegen means it did not
//! run. The rest are kernel contract breaches: an `if` that returned without
//! closing its merge, an or-pattern with no branches.
//!
//! Two of these constants are *runtime* panic text rather than a compiler
//! error — the non-exhaustive `match` and the trait-dispatch default arm. They
//! are emitted into the binary in place of LLVM `unreachable`, which is `ud2`
//! at `-O0` and undefined behaviour above it: a program that falls through
//! must say so, not miscompile.

/// `for (x of expr)` / `for (x in expr)` where `expr` is not a
/// `Range<T>` requires the iterator protocol (`expr.iter()`,
/// `Iterator::next`, `Iterator::done`), which codegen does not
/// lower. Only `for (x of lo..hi)` is supported; any other iterable
/// is rejected here rather than silently mis-lowered.
pub const UNSUPPORTED_FOR_OVER_NON_RANGE: &str =
    "for-of/for-in over a non-Range iterable — iterator protocol \
     lowering is pending; only `for (x of lo..hi)` is currently supported";

/// Both `if` engines leave the builder at the merge block, so reaching the seal
/// with the builder in no block means one of them returned without closing — a
/// kernel contract breach, not a shape a program can produce.
pub const IF_MERGE_NOT_POSITIONED: &str =
    "internal: lower_if reached its merge with the builder in no block";

/// A `Compound { op: Bit(_) }` reached codegen with a non-integer
/// operand after coercion to the result type — sema's `compound`
/// bitwise gate (mirror of `binary::bit::check`) should have rejected
/// `f &= g` / `b ^= c` upstream with E0001. Surfacing this as a typed
/// internal error keeps `apply_bit_op` from meeting a float where it
/// narrows its operand to an integer.
pub const COMPOUND_BIT_NON_INTEGER: &str =
    "compound bitwise op lowered a non-integer operand — sema's bitwise gate \
     should have rejected a float / bool compound bit";

/// A scalar-integer compound arith op (`+= -= *= /= %=` on an integer
/// result type) lowered an operand that is not an `IntValue` after
/// coercion. The `Vec` result type is routed to `arith_vector` before
/// this point, so a non-integer here means an unexpected LLVM shape;
/// surfacing it as a typed internal error keeps `apply_arith_op` from
/// meeting one where it narrows its operand to an integer.
pub const COMPOUND_ARITH_NON_INTEGER: &str =
    "compound arithmetic op lowered a non-integer operand on the integer path";

/// A scalar-float compound arith op lowered an operand that is not a
/// `FloatValue` after coercion. Mirrors [`COMPOUND_ARITH_NON_INTEGER`]
/// for the float path so `into_float_value()` never panics on an
/// unexpected LLVM shape.
pub const COMPOUND_ARITH_NON_FLOAT: &str =
    "compound arithmetic op lowered a non-float operand on the float path";

pub const INC_DEC_NON_NUMERIC: &str = "inc/dec on non-numeric lvalue";

pub const BREAK_OUTSIDE_LOOP: &str = "break outside loop";
pub const CONTINUE_OUTSIDE_LOOP: &str = "continue outside loop";
pub const NULL_COALESCE_LHS_NOT_PTR: &str =
    "?? lhs must lower to a pointer (sema must reject non-pointer lhs)";
pub const NULLABLE_TAGGED_NOT_STRUCT: &str = "tagged Nullable must lower to a { i1, T } struct";
pub const RANGE_BINARY_NON_RANGE_TYPE: &str =
    "RangeBinary expression typed as non-Range — sema/codegen invariant broken";
pub const TAIL_RETURNS_NO_RESULT: &str = "tail_returns set but body has no result expression";

// Per-runtime-call "returned void where a basic value was expected"
// invariants are emitted through `runtime_basic_call_returned_void(symbol)`
// (see `error::msg::runtime`), keyed by the runtime symbol name.

pub const RANGE_STRUCT_LOAD_FAILED: &str = "Range struct load failed";

pub const DO_WHILE_NO_CONDITION: &str = "do-while requires a condition expression";
pub const MEMSET_IDIOM_UNSIZED: &str = "memset idiom: element type has no static size";
pub const MEMCPY_IDIOM_UNSIZED: &str = "memcpy idiom: element type has no static size";
pub const ARRAY_COPY_NON_INDEXABLE_RECEIVER: &str =
    "ArrayCopy: dst or src is not an indexable buffer — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const ARRAY_MOVE_NON_POINTER_RECEIVER: &str =
    "ArrayMove: dst or src is not pointer-like — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const MEMMOVE_IDIOM_UNSIZED: &str = "memmove idiom: element type has no static size";
pub const FOR_OF_RANGE_NO_INSERT_BLOCK: &str = "for_of_range: no insert block";
pub const FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED: &str =
    "destructuring for-of over Range is not supported";
pub const FOR_OF_RANGE_NOT_RANGEBINARY: &str = "for_of_range iterable is not a RangeBinary";
pub const FOR_OF_RANGE_INDUCTION_UNBOUND: &str =
    "for_of_range: induction local must be bound when lowering the loop exit";
pub const FOR_OF_RANGE_ELEM_NOT_INTEGER: &str =
    "for_of_range: range element type is not an integer — sema's hir_checks::range_check (E0518) must reject a floating-point for-of range before codegen";

// The `abs` builtin — `hir_codegen::builtins::emit_abs`.
// Sema's `transforms::abs_idiom` synthesises `Call(Builtin(abs), [Mod])`
// from the source pattern `let v = e % c; if v < 0 { v = -v; }`. The
// codegen emitter routes that to `@llvm.abs.iN`; the messages below
// fire only on shapes the rewriter is supposed to have filtered out.

pub const SREM_ABS_UNSUPPORTED_TY: &str = "abs builtin: unsupported integer type";
pub const LLVM_ABS_NO_VALUE: &str = "@llvm.abs returned no value";

pub const STRUCT_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "struct pattern scrutinee is not a pointer (sema must \
     have rejected the mismatch)";
pub const NULL_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "null pattern scrutinee is not a pointer (sema must have \
     rejected the non-pointer scrutinee)";

/// Panic message emitted at runtime when a `match` falls through every
/// arm — sema's exhaustiveness check is queued, so this surfaces a
/// real diagnostic instead of LLVM `unreachable` (which is `ud2` at
/// -O0 and `undef` at -O2+).
pub const NONEXHAUSTIVE_MATCH_PANIC: &str = "non-exhaustive match: scrutinee did not match any arm";

/// Runtime panic message for the trait-dispatch `switch` default arm.
/// Conformance (`hir_checks::trait_conformance`) makes the implementor
/// set exhaustive, so no `__type_id` outside it can reach the default;
/// should the `trait_dispatch_rows` table ever drift from the live class set,
/// this surfaces a diagnostic instead of LLVM `unreachable` UB.
pub const TRAIT_DISPATCH_NO_MATCH_PANIC: &str =
    "trait dispatch: receiver __type_id matched no implementor (vtable drift)";

/// `Or`-pattern emitted with zero branches — sema bug, would
/// otherwise compile to a match arm that never fires.
pub const MATCH_OR_EMPTY_BRANCHES: &str = "or-pattern emitted with zero branches (sema invariant)";

/// Pointer comparison reached `cmp_pointers` with an ordering
/// predicate (Less / Greater / …). Sema's `is_ordered` only accepts
/// numeric / char / unit; a pointer ordering escape is a sema bug.
pub const CMP_POINTERS_ORDERED_UNSUPPORTED: &str =
    "ordered comparison on pointers reached codegen — sema's \
     `is_ordered` should reject this";
