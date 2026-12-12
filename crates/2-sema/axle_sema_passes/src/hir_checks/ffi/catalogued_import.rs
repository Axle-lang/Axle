//! A native binding to a symbol the runtime catalogue declares — or an
//! `extern "C"` export that defines one — must have the catalogue's shape.
//!
//! Pipeline role: a blocking check over the finished function table. Entry: a
//! `HirProgram` whose natives and exports carry their linked symbol
//! (`HirFunction::linked_symbol`). Exit: E0764 on a binding whose arity, a
//! parameter or its return contradicts the row `abi::runtime_fn` holds for
//! that symbol. Rewrites nothing.
//!
//! Why here and not at emission: codegen declares a catalogued symbol through
//! its row, so it holds both signatures and does refuse the pair — but as an
//! internal error with no span, after sema has accepted the declaration. Read
//! here, the same contradiction points at the declaration and reads as what it
//! is: a claim about foreign code the catalogue already answers.
//!
//! Which way conservative runs: towards silence. A type is compared only when
//! its machine shape is certain from the type alone — the integer and float
//! widths the catalogue speaks, a raw pointer or a dynamic array (a pointer),
//! `bool`, `void`. Any other type is not judged, and codegen's internal error
//! stays the net under it; a wrong verdict here would refuse a binding that
//! links.

use axle_common::abi::runtime_fn::{def_for_symbol, ParamTy, ReturnTy, RuntimeFnDef};
use axle_hir_core::ty::HirType;

use axle_hir::pretty;
use axle_hir::program::{HirFunction, HirProgram};

use crate::error::SemanticError;

/// Refuse every native binding or export its catalogue row contradicts — the
/// first contradiction of each, since one wrong signature is one mistake. An
/// export is held to the row as a binding is: codegen declares the symbol once,
/// from the row, and a definition of another shape is the same conflict.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program
        .functions
        .iter()
        .filter(|f| f.is_native || f.c_export)
    {
        let Some(row) = def_for_symbol(f.linked_symbol()) else {
            continue;
        };
        if let Some(error) = contradiction(program, f, row) {
            errors.push(error);
        }
    }
}

/// The machine shape of a value, as far as the catalogue describes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    I32,
    I64,
    F64,
    Ptr,
    Bool,
    Void,
}

impl Shape {
    fn of_param(ty: ParamTy) -> Shape {
        match ty {
            ParamTy::Ptr => Shape::Ptr,
            ParamTy::I32 => Shape::I32,
            ParamTy::I64 => Shape::I64,
            ParamTy::F64 => Shape::F64,
        }
    }

    fn of_return(ty: ReturnTy) -> Shape {
        match ty {
            ReturnTy::Void => Shape::Void,
            ReturnTy::Ptr => Shape::Ptr,
            ReturnTy::I32 => Shape::I32,
            ReturnTy::I64 => Shape::I64,
            ReturnTy::Bool => Shape::Bool,
        }
    }

    /// The shape `ty` certainly lowers to, or `None` when the type alone does
    /// not settle it.
    fn of_type(ty: &HirType) -> Option<Shape> {
        match ty {
            HirType::I32 | HirType::U32 => Some(Shape::I32),
            HirType::I64 | HirType::U64 => Some(Shape::I64),
            HirType::F64 => Some(Shape::F64),
            HirType::Bool => Some(Shape::Bool),
            HirType::Unit => Some(Shape::Void),
            HirType::Ptr(_) => Some(Shape::Ptr),
            other if other.is_dynamic_array() => Some(Shape::Ptr),
            _ => None,
        }
    }

    /// The shape as a diagnostic names it.
    fn describe(self) -> &'static str {
        match self {
            Shape::I32 => "a 32-bit integer",
            Shape::I64 => "a 64-bit integer",
            Shape::F64 => "an `f64`",
            Shape::Ptr => "a pointer",
            Shape::Bool => "a `bool`",
            Shape::Void => "nothing",
        }
    }
}

/// The first thing the declaration says that the row certainly does not.
fn contradiction(
    program: &HirProgram,
    f: &HirFunction,
    row: &RuntimeFnDef,
) -> Option<SemanticError> {
    let symbol = f.linked_symbol();
    if f.params.len() != row.params.len() {
        return Some(SemanticError::catalogued_binding_arity(
            &f.name,
            symbol,
            f.params.len(),
            row.params.len(),
            f.span,
        ));
    }
    let render = |ty: &HirType| pretty::pretty_type(&program.types, ty);
    for (index, (param, expected)) in f.params.iter().zip(row.params).enumerate() {
        let expected = Shape::of_param(*expected);
        if Shape::of_type(&param.ty).is_some_and(|written| written != expected) {
            return Some(SemanticError::catalogued_binding_param(
                &f.name,
                symbol,
                index + 1,
                &render(&param.ty),
                expected.describe(),
                f.span,
            ));
        }
    }
    let expected = Shape::of_return(row.ret);
    Shape::of_type(&f.return_type)
        .is_some_and(|written| written != expected)
        .then(|| {
            SemanticError::catalogued_binding_return(
                &f.name,
                symbol,
                &render(&f.return_type),
                expected.describe(),
                f.span,
            )
        })
}
