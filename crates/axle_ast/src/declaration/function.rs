//! Function declarations and their parameter / generic shapes.

use super::variable::OwnershipKind;
use crate::statement::Block;
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    pub body: Block,
    /// Exception types that can be thrown (must be classes extending Exception).
    pub throws: Vec<AxleType>,
    pub is_synchronized: bool,
    pub is_async: bool,
    pub is_native: bool,
    /// `inline fn` — user request to hint inlining. Sema's
    /// `inline_decision` escalates the LLVM inline hint to at least
    /// `Hint` for such functions; ignored on `native`/`async`
    /// (nothing to inline).
    pub is_inline: bool,
    /// Class-level `static fn` — no implicit `self` parameter, dispatched
    /// via the class name (`Math.sqrt(x)`) rather than an instance. Always
    /// `false` for free functions; the parser sets it on class members
    /// declared with the `static` modifier. Sema/codegen still treat it
    /// like a regular method today; the distinction is wired through the
    /// AST so the future static-dispatch pass has the flag available.
    pub is_static: bool,
    /// `abstract fn f(…) : T ;` — a class method declared without a
    /// body. Only legal inside an `abstract class`; the parser emits an
    /// empty `body` and the obligation to override is enforced by sema
    /// (a non-abstract subclass must supply a concrete method). Always
    /// `false` for free functions and concrete methods.
    pub is_abstract: bool,
    pub generic_params: Vec<GenericParam>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub param_type: AxleType,
    pub ownership: OwnershipKind,
    pub span: Span,
    pub noalias: bool,
}

#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    pub constraints: Vec<String>,
    pub span: Span,
}
