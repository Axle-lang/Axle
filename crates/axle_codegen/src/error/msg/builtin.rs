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

/// BuiltinId indexed past `BUILTIN_NAMES`.
pub fn builtin_id_out_of_range(id: impl std::fmt::Display) -> String {
    format!("BuiltinId({}) not in BUILTIN_NAMES", id)
}

/// `print` / `println` argument has a HIR type the printf
/// dispatcher doesn't recognise.
pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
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

/// A builtin invoked with the wrong arity — sema's call sites are
/// expected to enforce it, so reaching codegen with another count
/// is a builder bug.
pub fn builtin_wrong_arity(name: &str, expected: usize, got: usize) -> String {
    format!("{} expects {} argument(s), got {}", name, expected, got)
}

/// `hash_key(k)` invoked with the wrong arity. Sema enforces 1
/// arg at the call site, so reaching codegen with another count
/// is a builder bug rather than a user error.
pub fn hash_key_arity(got: usize) -> String {
    format!("hash_key: expected 1 argument, got {}", got)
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

/// `compare(a, b)` invoked with the wrong arity. The generic-sort
/// enabler passes exactly two operands, so reaching codegen with
/// another count is a builder bug rather than a user error.
pub fn compare_arity(got: usize) -> String {
    format!("compare: expected 2 arguments, got {}", got)
}

/// `compare(a, b)` with an operand type the three-way dispatcher can't
/// order (e.g. a user class, tuple, or array — no total order defined).
pub fn compare_unsupported_ty(ty: impl std::fmt::Debug) -> String {
    format!("compare: unsupported operand type {:?}", ty)
}

/// `compare` lowering called the pure-Axle `__stringCompare` but the
/// LLVM call site yielded no SSA value (extern declared with the wrong
/// return type).
pub const COMPARE_STRING_NATIVE_NO_VALUE: &str =
    "compare: stdlib __stringCompare returned void unexpectedly";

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

/// Vector load / store `set_alignment(1)` was rejected by inkwell —
/// would only happen if the underlying inkwell shape changed. The
/// override is required because the user-level `f32x8.load(buf, i)`
/// has no alignment contract on `&buf[i]`, so an aligned load risks
/// a SIGSEGV on misaligned `i`.
pub const VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED: &str =
    "vector_builtins: set_alignment(1) rejected by inkwell";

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

/// `cttz_iN` / `ctlz_iN` / `popcnt_iN` invoked with the wrong
/// arity. Sema enforces one arg at the call site, so reaching
/// codegen with another count is a builder bug.
pub fn bit_intrinsic_arity(intrinsic: impl std::fmt::Display, got: usize) -> String {
    format!("{}: expected 1 argument, got {}", intrinsic, got)
}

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

/// `rotl_i64(x, n)` / `rotr_i64(x, n)` reached codegen with the wrong
/// arity. The funnel-shift lowering needs the value and the rotate
/// count; sema's `rotateLeft64` / `rotateRight64` wrappers pass exactly
/// two, so another count is a builder bug.
pub fn rotate_intrinsic_arity(intrinsic: impl std::fmt::Display, got: usize) -> String {
    format!("{}: expected 2 arguments, got {}", intrinsic, got)
}

/// `string_byte_at(s, i)` / `string_len(s)` reached codegen with
/// the wrong arity. Sema enforces 2 / 1 args respectively; another
/// count is a builder bug.
pub fn string_intrinsic_arity(
    intrinsic: impl std::fmt::Display,
    expected: usize,
    got: usize,
) -> String {
    format!(
        "{}: expected {} argument(s), got {}",
        intrinsic, expected, got
    )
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

/// `__string_byte_len` lowering invoked outside an active basic
/// block — the inkwell builder had no insertion point. Means a
/// previous codegen step left the builder un-positioned; the
/// strlen CFG can't be attached anywhere.
pub const STRLEN_NO_INSERT_BLOCK: &str = "__string_byte_len: builder has no active insert block";

/// `timeout` lowering needed the current basic block for its phi
/// incoming edge but the builder had no insertion point.
pub const AWAIT_TIMEOUT_NO_INSERT_BLOCK: &str = "timeout: builder has no active insert block";

/// `__string_byte_len`'s active insert block had no parent
/// function — a free-standing block that isn't owned by any LLVM
/// function. Can't append the strlen sub-blocks without a parent.
pub const STRLEN_NO_PARENT_FN: &str = "__string_byte_len: insert block has no parent function";
