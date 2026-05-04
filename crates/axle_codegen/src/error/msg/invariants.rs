//! Internal invariant violations + unsupported-feature templates.
//!
//! Two flavours grouped together because they both describe
//! "compiler couldn't lower this" rather than user-input
//! diagnostics:
//!
//! * **Invariants** — sema-vs-codegen contract violations (a
//!   variant of `HirExprKind::Error` reaches codegen, an LLVM
//!   index slips past `BUILTIN_NAMES`, a stdlib handle class
//!   misses its synthetic ctor, …). Surface as
//!   [`crate::error::CodegenError::Internal`] at the call site.
//! * **Unsupported** — features the HIR accepts but the backend
//!   has not yet lowered (`try-with-resources`, `unset`, nested
//!   type declarations, non-Range for-of, …). Surface as
//!   [`crate::error::CodegenError::Unsupported`].

/// Index lvalue whose receiver isn't a pointer / array.
pub fn index_lvalue_non_indexable(other: impl std::fmt::Debug) -> String {
    format!("Index lvalue over non-indexable type: {:?}", other)
}

/// Index receiver that isn't a pointer / array at all — shared
/// by the read and write paths through
/// [`crate::hir_codegen::mem::compute_index_gep`].
pub fn index_receiver_not_indexable(other: impl std::fmt::Debug) -> String {
    format!("Index receiver is not a pointer or array: {:?}", other)
}

/// Stdlib-handle-class lookup returned a non-class `HirTypeDef`.
pub fn stdlib_handle_not_class(id: axle_hir::TypeId) -> String {
    format!("stdlib handle TypeId({}) is not a class", id.0)
}

/// Stdlib handle class's method list is missing the synthetic
/// `_new` ctor that `stdlib_class::register_synthetic_ctor`
/// should have appended.
pub fn stdlib_class_no_new_ctor(class_name: &str) -> String {
    format!(
        "stdlib class `{}` has no `_new` ctor registered on its method list",
        class_name
    )
}

/// `HirCallTarget` variant the codegen doesn't lower yet
/// (Lambda / Import).
pub fn call_target_not_implemented(discrim: impl std::fmt::Debug) -> String {
    format!(
        "hir_codegen: call target not yet implemented: {:?}",
        discrim
    )
}

/// `StringId` overran the program's interned-string table —
/// HIR / codegen out-of-sync.
pub fn string_id_out_of_range(id: impl std::fmt::Display) -> String {
    format!("string id {} out of range", id)
}

/// String literal contained a NUL the LLVM `CString` wrapper
/// can't carry.
pub fn interior_nul_in_string(err: impl std::fmt::Display) -> String {
    format!("interior NUL in string literal: {}", err)
}

/// LLVM didn't return a parameter at the index the HIR call
/// arity claimed — codegen / inkwell out-of-sync.
pub fn param_index_missing(i: impl std::fmt::Display) -> String {
    format!("param index {} missing on LLVM function", i)
}

/// `IntLiteral` carries a non-integer `HirType`.
pub fn int_literal_non_integer_type(ty: impl std::fmt::Debug) -> String {
    format!("IntLiteral with non-integer HirType: {:?}", ty)
}

/// `FloatLiteral` carries a non-float `HirType`.
pub fn float_literal_non_float_type(ty: impl std::fmt::Debug) -> String {
    format!("FloatLiteral with non-float HirType: {:?}", ty)
}

// ── Internal invariant violations — phrasing shared across sites.

pub const HIR_ERROR_REACHED_CODEGEN: &str =
    "HirExprKind::Error reached codegen — sema should have stopped compilation";
pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HirStmtKind::Error reached codegen — sema should have stopped compilation";
pub const HIR_TYPE_ERROR_REACHED_CODEGEN: &str =
    "HirType::Error reached codegen — sema should have stopped compilation";
pub const NO_ENCLOSING_FUNCTION: &str = "no enclosing function (builder has no insertion block)";
pub const SELF_PARAM_MISSING: &str =
    "super(...) called outside a method/ctor — current_this missing";
pub const ARGV_PARAM_MISSING: &str = "thunk missing argv parameter";

// ── Unsupported feature templates.

pub const UNSUPPORTED_TRY_RESOURCES: &str =
    "try-with-resources — RAII-style resource cleanup not yet lowered";
pub const UNSUPPORTED_UNSET: &str = "unset statement (no defined runtime semantics)";
pub const UNSUPPORTED_NESTED_TYPE: &str = "nested type declarations (class/struct in fn)";

// ── `super(...)` lowering — see `hir_codegen::super_call`.

pub const SUPER_OUTSIDE_CLASS: &str = "super(...) outside of a class method (no enclosing class)";
pub const SUPER_BASE_MISSING: &str = "super(...) in a class with no base";

// ── `spawn` lowering — see `hir_codegen::concurrency::spawn`.

pub const SPAWN_HANDLE_CLASS_METHOD: &str =
    "spawn on a stdlib handle-class method is not supported — \
     call the method outside the spawn and pass the result";
pub const SPAWN_TARGET_NOT_DIRECT: &str = "spawn supports top-level functions, methods, and \
     `spawn new Class(args)` — this call shape is not handled";
pub const SPAWN_HANDLE_CLASS_CTOR: &str = "spawn on a stdlib handle class is not supported — \
     construct it outside the spawn and pass the handle";
pub const SPAWN_CLASS_NO_CTOR: &str = "spawn on a class with no constructor is not supported — \
     default-init isn't defined for concurrent construction";
pub const SPAWN_NOT_DIRECT_CALL: &str =
    "spawn expression must be a direct function call or constructor — \
     closure capture not yet implemented";

/// `HirExprKind::Global(id)` — top-level globals don't yet emit as
/// LLVM module globals. The diagnostic interpolates the referenced
/// symbol name to make the failure greppable.
pub fn top_level_global_unsupported(name: &str) -> String {
    format!(
        "top-level globals are not yet emitted as LLVM module globals \
         (referenced: `{}`)",
        name
    )
}

/// `for (x of expr)` / `for (x in expr)` where `expr` is not a
/// `Range<T>` requires the iterator protocol (`expr.iter()`,
/// `Iterator::next`, `Iterator::done`), which has not yet been
/// lowered. The previous behaviour silently ran the body
/// **exactly once** with the loop variable zero-initialised,
/// producing binaries that "compiled" but didn't honour the
/// source semantics. A future change will replace this stub with
/// real iterator-protocol lowering.
pub const UNSUPPORTED_FOR_OVER_NON_RANGE: &str =
    "for-of/for-in over a non-Range iterable — iterator protocol \
     lowering is pending; only `for (x of lo..hi)` is currently supported";

// ── `fill_heap_buffer` invariants — `aggregates::array::fill_heap_buffer`
//    uses these for the three internal-bug paths (no enclosing
//    function, detached BB, and the unsized-element case the
//    `memset` fast path can hit if a future type lands without a
//    statically-known size). Centralised here so a future rename
//    of either helper only edits one site.

pub const FILL_HEAP_BUFFER_NO_INSERT_BLOCK: &str = "fill_heap_buffer: no insert block";
pub const FILL_HEAP_BUFFER_DETACHED_BLOCK: &str = "fill_heap_buffer: detached block";
pub const FILL_HEAP_BUFFER_UNSIZED_ELEMENT: &str =
    "fill_heap_buffer: unsized element type for memset";
