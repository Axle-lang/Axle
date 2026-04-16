//! Field resolution — per-field-access information produced by Pass 2.
//!
//! For every `Expression::FieldAccess` (and assignment target of the
//! same shape), sema records which struct/class owns the field, its
//! zero-based index in that owner's declaration, the field's type, and
//! (for class-hierarchy inheritance) which base class actually declared
//! the field.
//!
//! Codegen can consume this map directly to perform a GEP, replacing the
//! per-call string lookup that currently lives in
//! `axle_codegen::ir::structs::find_field_index`.
//!
//! Clé = `NodeId`, jamais `span.start` — conformément à R6 de l'audit.

use axle_ast::AxleType;
use axle_common::NodeId;
use std::collections::HashMap;

/// Resolved information for a single `FieldAccess` expression.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedField {
    /// Name of the struct or class declaring the field (either directly
    /// or via inheritance — see `inherited_from`).
    pub owner_name: String,
    /// Zero-based field index in the owner's declaration order.
    /// Codegen may further offset for a vtable slot on classes.
    pub field_index: u32,
    /// Field's declared type.
    pub field_type: AxleType,
    /// If the field was inherited from a base class, this records the
    /// base's name (None when the field is declared directly on `owner_name`).
    pub inherited_from: Option<String>,
}

/// Per-FieldAccess resolution table keyed by the access expression's NodeId.
#[derive(Debug, Clone, Default)]
pub struct FieldResolution {
    resolved: HashMap<NodeId, ResolvedField>,
}

impl FieldResolution {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, id: NodeId, resolved: ResolvedField) {
        self.resolved.insert(id, resolved);
    }

    pub fn get(&self, id: NodeId) -> Option<&ResolvedField> {
        self.resolved.get(&id)
    }

    pub fn len(&self) -> usize {
        self.resolved.len()
    }

    pub fn is_empty(&self) -> bool {
        self.resolved.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_get() {
        let mut fr = FieldResolution::new();
        let id = NodeId::new(7);
        fr.insert(
            id,
            ResolvedField {
                owner_name: "Point".into(),
                field_index: 1,
                field_type: AxleType::I32,
                inherited_from: None,
            },
        );
        let r = fr.get(id).unwrap();
        assert_eq!(r.owner_name, "Point");
        assert_eq!(r.field_index, 1);
        assert_eq!(r.field_type, AxleType::I32);
        assert!(r.inherited_from.is_none());
    }
}
