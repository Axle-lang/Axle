//! `HirCallTarget` (which callable a `Call` resolves to) and
//! `HirLValue` (left-hand side of an assignment / compound /
//! inc-dec). Kept in their own file because they're enums consumed
//! by every codegen call-site dispatcher and every ownership
//! lvalue-write walker — splitting them out from the payload structs
//! makes the call-site / lvalue surface obvious at a glance.

use super::HirExpr;
use crate::ids::{BuiltinId, FunctionId, ImportId, LocalId, MethodId, ParamId, TypeId};

/// Which callable a `Call` resolves to.
///
/// Variant support asymmetry: `Function` / `Method` / `Constructor`
/// / `Builtin` are fully supported. `Lambda` and `Import` are
/// accepted by sema (so analysis on partial programs keeps walking)
/// but rejected by `axle_codegen::hir_codegen::calls` with
/// `Unsupported(call_target_not_implemented(...))`. The HIR is
/// deliberately more expressive than the backend so closure
/// conversion / link-time import resolution can land independently
/// without retooling the IR shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirCallTarget {
    /// Top-level function.
    Function(FunctionId),
    /// Method on a class/interface.
    Method { class: TypeId, method: MethodId },
    /// Built-in function (`print`, `println`, …).
    Builtin(BuiltinId),
    /// Constructor for a class.
    Constructor(TypeId),
    /// Closure captured as a local. **Codegen rejects.**
    Lambda(LocalId),
    /// Imported symbol, resolved at link time. **Codegen rejects.**
    Import(ImportId),
}

/// Left-hand side of an assignment / compound-assignment / inc-dec.
#[derive(Debug, Clone)]
pub enum HirLValue {
    Local(LocalId),
    Param(ParamId),
    Field {
        receiver: Box<HirExpr>,
        index: u32,
        origin: TypeId,
    },
    Index {
        receiver: Box<HirExpr>,
        idx: Box<HirExpr>,
        /// Mirrors [`super::HirIndexExpr::idx_signedness`]. Stamped
        /// by `axle_sema::hir_builder::analysis::index_signedness`
        /// so codegen reads the field instead of re-classifying the
        /// idx expression at the write site.
        idx_signedness: super::signedness::IndexSignedness,
    },
    Deref(Box<HirExpr>),
    /// Sema emitted a diagnostic; this lvalue is invalid and must not
    /// reach codegen. Analogous to `HirExprKind::Error` (C-06).
    Error,
}
