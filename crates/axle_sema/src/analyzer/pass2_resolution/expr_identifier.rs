//! Identifier and `this` expression type resolution.
//!
//! Looks the name up in the symbol table and returns its type.
//! If the name is unbound, falls back to checking whether the current
//! method's `self` parameter has a field with that name — this makes
//! unqualified field references inside methods (`return 2024 - age;`)
//! resolve as if they were `self.age`.
//!
//! If neither resolution succeeds, returns
//! `SemanticError::undefined_variable`.

use crate::{SemanticError, SemanticResult, SymbolKind};
use axle_ast::{AxleType, Span};

impl crate::Analyzer {
    /// Resolve the type of an `Identifier(name)` expression.
    ///
    /// If `name` is not in scope but the enclosing method's `self`
    /// parameter has a field with that name, return that field's type
    /// (implicit-self fallback). Codegen mirrors this rule so the
    /// unqualified reference is loaded via a `self.field` GEP.
    ///
    /// # Errors
    /// Returns [`SemanticError::undefined_variable`] if `name` is not
    /// bound in any enclosing scope and is not an implicit field of
    /// `self`.
    pub(crate) fn infer_identifier_type(
        &mut self,
        name: &str,
        span: Span,
    ) -> SemanticResult<AxleType> {
        if let Some(sym) = self.symbol_table.lookup(name) {
            return Ok(sym.symbol_type);
        }
        if let Some(field_ty) = self.lookup_implicit_self_field(name) {
            return Ok(field_ty);
        }
        Err(vec![SemanticError::undefined_variable(name, span)])
    }

    /// If `self` is in scope and its Named type has a field `name`,
    /// return that field's type. Used to resolve unqualified field
    /// references inside class methods.
    fn lookup_implicit_self_field(&self, name: &str) -> Option<AxleType> {
        let self_ty = self.symbol_table.lookup("self").map(|s| s.symbol_type)?;
        let class_name = match &self_ty {
            AxleType::Named { name, .. } => name.clone(),
            AxleType::Pointer(inner) => match inner.as_ref() {
                AxleType::Named { name, .. } => name.clone(),
                _ => return None,
            },
            _ => return None,
        };
        let class_sym = self.symbol_table.lookup(&class_name)?;
        let fields = match &class_sym.kind {
            SymbolKind::Class { fields, .. } => fields,
            SymbolKind::Struct { fields, .. } => fields,
            _ => return None,
        };
        fields
            .iter()
            .find(|(fname, _)| fname == name)
            .map(|(_, ty)| ty.clone())
    }
}

