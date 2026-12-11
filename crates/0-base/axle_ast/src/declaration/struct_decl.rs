//! Struct declarations and their fields.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::extern_abi::ExternAbi;
use super::function::FunctionDecl;
use super::variable::Mutability;
use super::{GenericParam, HasGenericParams, Visibility};
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    pub methods: Vec<FunctionDecl>,
    pub generic_params: Vec<GenericParam>,
    /// The traits the `:` list names (`struct Rect : Area { … }`).
    pub implements: Vec<String>,
    /// `extern "C" struct Name { … }` — the layout is that ABI's, so nothing
    /// may reorder its fields or fold a child into it. What the marker is to a
    /// call, it is here to a layout: a declaration that the shape belongs to
    /// the other side of the boundary and is not the compiler's to improve.
    pub extern_abi: Option<ExternAbi>,
    /// Annotations written above this declaration.
    ///
    /// Also present on the enclosing [`crate::declaration::Declaration`]; kept here so a
    /// consumer holding only the `StructDecl` — sema's type lowering — reads
    /// them the same way it reads a class's.
    pub annotations: Vec<Annotation>,
}

impl HasGenericParams for StructDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub field_type: AxleType,
    pub annotations: Vec<Annotation>,
    pub visibility: Visibility,
    pub mutability: Mutability,
    /// `static` field — class-level storage rather than a per-instance
    /// slot. Excluded from the instance layout and registered as a global
    /// named `Class::FIELD`; a struct has no class to hold one, so the
    /// parser refuses it there.
    pub is_static: bool,
    /// `readonly` field — assignable only inside the owning class's
    /// constructor (on `self`); any other write is rejected by sema.
    pub is_readonly: bool,
    /// `kind : EventKind = EventKind::None;` — the value a **struct** literal
    /// uses for this field when it does not supply one.
    ///
    /// The expression is evaluated at each construction site, not once at
    /// declaration: it is the source the literal would otherwise have to
    /// repeat, so it means there what it would mean written there. A class
    /// field cannot carry one — a class is built by its constructor, which is
    /// the thing that would have to run it — and sema rejects that shape.
    ///
    /// Boxed because a default is the rare case: stored inline, one
    /// `Expression` on every field widens `StructField` — and through it
    /// `ClassMember` — for all the fields that declare none, which is nearly
    /// all of them.
    pub default: Option<Box<crate::expression::Expression>>,
    pub span: Span,
}
