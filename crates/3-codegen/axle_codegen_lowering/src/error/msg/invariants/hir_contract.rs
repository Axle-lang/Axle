//! A HIR shape codegen was handed that sema had to have refused.
//!
//! The family that names the *node* rather than the construct it lowers: an
//! `Error` variant that reached the back end, an id outside the table it
//! indexes, a literal whose stamped `HirType` is not its own kind, a callee
//! sema did not type by its signature. Every one of them is a break in the
//! contract that sema decides and codegen transcribes, so every one surfaces
//! as [`crate::error::CodegenError::Internal`] and none is reachable from a
//! program the user can write.
//!
//! Shapes a sema *gate* should have rejected — where the diagnostic exists and
//! the program merely slipped past it — live in
//! [`crate::error::msg::gate_violations`] instead.

use std::fmt::{Debug, Display};

use axle_hir_core::ids::LocalId;

/// Two `HirLocal`s of one function carry the same `LocalId` — a sema-side
/// write-once violation, the shape a minter seeded from `locals.len()`
/// produces over a table with holes.
///
/// Refused in every build profile: the index would otherwise keep whichever
/// binding came second, and `current_local` would answer with the wrong
/// `slot_class` or `static_buf_count` with nothing red.
pub fn duplicate_local_id(fn_name: &str, id: LocalId, first: u32, second: u32) -> String {
    format!(
        "duplicate LocalId {id} in `{fn_name}` at positions {first} and {second}: \
         a sema minter handed one id to two bindings"
    )
}

/// A `HirCallTarget` variant (`Lambda`, `Import`) codegen has no lowering for.
pub fn call_target_not_implemented(discrim: impl Debug) -> String {
    format!("lowering: call target not yet implemented: {:?}", discrim)
}

/// A `StringId` outside the program's interned-string table.
pub fn string_id_out_of_range(id: impl Display) -> String {
    format!("string id {} out of range", id)
}

/// A string literal holding a NUL the kernel's C-string constant cannot carry.
pub fn interior_nul_in_string(err: impl Display) -> String {
    format!("interior NUL in string literal: {}", err)
}

/// `IntLiteral` carries a non-integer `HirType`.
pub fn int_literal_non_integer_type(ty: impl Debug) -> String {
    format!("IntLiteral with non-integer HirType: {:?}", ty)
}

/// `FloatLiteral` carries a non-float `HirType`.
pub fn float_literal_non_float_type(ty: impl Debug) -> String {
    format!("FloatLiteral with non-float HirType: {:?}", ty)
}

/// A `CheckedIntNarrowing` cast whose operand or target is not an integer.
/// Sema builds this kind only from `narrowChecked<T>(x)` after refusing every
/// non-integer pair with a typed diagnostic, so reaching codegen with one
/// means that gate was bypassed.
pub const CHECKED_NARROWING_NON_INTEGER: &str =
    "CheckedIntNarrowing cast between types that are not both integers";

/// A `CheckedIntNarrowing` whose target holds every value of its source, so
/// no comparison could fail.
///
/// Sema refuses that pair (`checked_narrow`'s lossless rule) before stamping
/// the kind; reaching codegen with one means the two readings of the same type
/// pair have drifted, and lowering it would drop the assertion the program
/// asked for.
pub const CHECKED_NARROWING_CHECKS_NOTHING: &str =
    "CheckedIntNarrowing cast whose target holds every value of its source — \
     sema must refuse a check that cannot fail";

/// A `CheckedIntNarrowing` into a bounded integer type. A bounded type is a
/// contract proven at compile time: the window proof withdraws every store check
/// it shows to hold and `E0820` refuses the rest, so reaching codegen with one
/// means that gate was bypassed. Only the explicit `T::exact(x)` is a checked
/// narrowing here, and its target is a plain integer.
pub const WINDOW_CHECK_REACHED_CODEGEN: &str =
    "CheckedIntNarrowing into a bounded integer type — sema must prove the window \
     or refuse the store";

/// A `FallibleIntNarrowing`, `SaturatingIntNarrowing`, `FallibleFloatToInt` or
/// `FallibleCodepoint` cast whose operand or target is not the numeric kind its
/// name says. Sema builds them only from `T::from(x)` / `T::clamp(x)` after
/// refusing every other pair with a typed diagnostic.
pub const CONVERSION_CAST_NOT_NUMERIC: &str =
    "checked numeric conversion between types of the wrong numeric kind — sema must \
     build it from a numeric source and an integer target";

/// An error expression survived sema.
pub const HIR_ERROR_REACHED_CODEGEN: &str =
    "HirExprKind::Error reached codegen — sema should have stopped compilation";
/// A `match type` survived sema, which resolves every one.
pub const MATCH_TYPE_REACHED_CODEGEN: &str =
    "HirExprKind::MatchType reached codegen — sema must resolve every `match type`";
/// An indirect call whose callee sema did not type as a function.
pub const INDIRECT_CALLEE_NOT_FUNCTION: &str =
    "HirCallTarget::Indirect callee is not `HirType::Function` — sema must type an \
     indirect callee by its function signature";

/// An error statement survived sema.
pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HirStmtKind::Error reached codegen — sema should have stopped compilation";
/// An error type survived sema.
pub const HIR_TYPE_ERROR_REACHED_CODEGEN: &str =
    "HirType::Error reached codegen — sema should have stopped compilation";
/// A function id outside the LLVM function table, which is declared and frozen
/// before body emission.
pub const EMIT_BODY_FN_INDEX_OUT_OF_RANGE: &str =
    "internal: function index out of range while emitting a body — the LLVM \
     function table is declared (and frozen) before body emission, so a missing \
     entry is an upstream invariant break";

/// Emission was asked for while the builder had no insertion block.
pub const NO_ENCLOSING_FUNCTION: &str = "no enclosing function (builder has no insertion block)";
/// A `super(...)` call lowered where no `self` is in scope.
pub const SELF_PARAM_MISSING: &str =
    "super(...) called outside a method/ctor — current_self missing";
/// `main`'s exit value reached `__axle_exit` as something other than an `i32`.
pub const EXIT_CODE_NOT_I32: &str =
    "main's exit value reached __axle_exit as a non-i32 — sema types main's \
     effective return as i32";
/// `emit_magic` is only routed `Div` and `Mod`; any other operator reaching it
/// means the eligibility gate drifted.
pub const MAGIC_DIVISION_FOR_NON_DIVISION: &str =
    "the magic-multiply division lowering was reached by an operator other than `/` or `%`";
/// A math routine is declared `T (T)`; a call to it with no result means the
/// declaration was built from another signature.
pub const VECTOR_MATH_YIELDS_NO_VALUE: &str =
    "a call to a math routine the runtime carries as a vector kernel yields no value";
/// A function the failure transport tagged whose declaration and exits
/// disagree about the transport.
pub const TAGGED_RETURN_NOT_A_PAIR: &str =
    "a function the failure transport tagged returns neither `{ i64, T }` nor a \
     bare tag, or carries no trailing failure record — its declaration and its \
     exits disagree about the transport";

/// A string literal's bytes are constants by construction and its global is
/// `{ i64, [N x i8] }`, so both the fold and the payload offset are decided
/// before a single instruction exists. Either answering `None` means the
/// literal reached codegen in a shape sema does not produce.
pub const STRING_LITERAL_NOT_CONSTANT: &str =
    "a string literal must fold to a constant global with its payload past the length header";

/// A `StringConcat` with fewer than two parts; sema builds it from at least two
/// operands. A one-part join returns its operand, which another name releases.
pub const STRING_CONCAT_TOO_FEW_PARTS: &str =
    "StringConcat reached codegen with fewer than two parts — sema invariant \
     violated (HIR `StringConcat` is produced from `a + b` or interpolation, ≥ 2 ops)";

/// `HirExprKind::Global(id)` whose id has no entry in
/// `HirProgram::globals` — sema registers one per top-level global, so a
/// miss is an internal invariant break, not a user error.
pub const GLOBAL_ID_OUT_OF_RANGE: &str =
    "Global(id) reached codegen with an id outside HirProgram::globals — \
     sema preregister_ids must push one HirGlobal per top-level constant";

// The lvalue side of the contract: these fire when the place sema recorded
// and the value codegen lowered disagree.

/// `self` used as a place where the function has no self parameter.
pub const SELF_OUTSIDE_METHOD: &str =
    "`self` used outside a method (no self parameter in current function)";
/// An error place survived sema.
pub const HIR_LVALUE_ERROR_REACHED_CODEGEN: &str =
    "HirLValue::Error reached codegen — sema should have stopped compilation";
/// A dereferenced place whose operand did not lower to a pointer.
pub const DEREF_LVALUE_OPERAND_NOT_POINTER: &str =
    "HirLValue::Deref operand lowered to a non-pointer LLVM value — \
     sema's deref_non_pointer gate should have rejected `*<non-pointer> = …`";

/// SIMD vector type whose element type is not a numeric scalar.
pub fn vec_non_scalar_elem(elem: impl Debug) -> String {
    format!(
        "HirType::Vec elem must be a numeric scalar (i8..i64 / f32 / f64), got {:?}",
        elem
    )
}

/// A structural violation the kernel refused to assemble (`IrError::Shape`):
/// a contract the lowerer relies on was broken, such as a diamond branch
/// producing a value with no live exit block. `what` names the violation.
pub fn ir_shape_violation(what: &str) -> String {
    format!("IR-assembly invariant violated: {what} — sema↔codegen contract breach")
}

/// [`ir_shape_violation`] plus the datum only the kernel held at the refusal
/// (which symbol drifted, which slot exceeded the arity, which predecessor
/// carried the conflicting φ value). `detail` is parenthesised after the
/// invariant, which stays the greppable part.
pub fn ir_shape_violation_detailed(what: &str, detail: &str) -> String {
    format!("IR-assembly invariant violated: {what} ({detail}) — sema↔codegen contract breach")
}

// SIMD intrinsic diagnostics live with the `VECTOR_BUILTIN_*` family in
// `error::msg::builtin`.
