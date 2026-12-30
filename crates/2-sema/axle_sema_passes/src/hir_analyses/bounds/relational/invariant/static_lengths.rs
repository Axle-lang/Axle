//! The length a static-array field has by its type: `items : i32[8]` is eight
//! slots in every instance, in every method, whoever writes it.
//!
//! The class-invariant engine states what a class *keeps*, and derives it from the
//! constructor and the methods that rebind a field. A static array's length is
//! not kept by any of them — it is the type's — so it never reaches the candidate
//! set, and an access `self.items[i]` is left with a length term (`FieldLen`) no
//! relation ties to a number. These edges supply the tie, `FieldLen(f) == N`, so
//! a ceiling on a counter (`count <= N`) can place `items[count]` in range.
//!
//! Entry: a class. Exit: the pair of edges per static-array field. They need no
//! verification and survive every gate that withdraws an edge naming a written
//! field, because a store into the field cannot change a length the type fixes.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program::{HirProgram, HirTypeDef};

use super::InvEdge;
use crate::hir_analyses::relational::domain::terms::Term;

/// `FieldLen(f) - Zero <= N` and `Zero - FieldLen(f) <= -N` for every field of
/// `class` declared as a static array of `N` elements.
///
/// A class with a base is skipped: its field indices are the flattened layout's,
/// which the declared field list does not number the same way.
pub(crate) fn static_length_edges(program: &HirProgram, class: TypeId) -> Vec<InvEdge> {
    let Some(HirTypeDef::Class {
        base: None, fields, ..
    }) = program.resolved_def(class)
    else {
        return Vec::new();
    };
    FieldIndex::numbered(fields)
        .filter_map(|(index, field)| match &field.ty {
            HirType::Array {
                size: ArraySize::Static(len),
                ..
            } => Some((index, i128::from(*len))),
            _ => None,
        })
        .flat_map(|(index, len)| {
            [
                (Term::FieldLen(index), Term::Zero, len),
                (Term::Zero, Term::FieldLen(index), -len),
            ]
        })
        .collect()
}
