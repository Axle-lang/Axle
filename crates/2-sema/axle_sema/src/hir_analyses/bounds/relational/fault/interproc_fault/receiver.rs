//! What a synthesised length-guard needs to *emit* a read of a container
//! parameter's length — type metadata, kept apart from the relational entry facts.
//!
//! **Entry**: a program. **Exit**: per function and parameter position, a
//! [`RecvMeta`] for a length-exposing container parameter, `None` for anything else.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirProgram, TypeId};

use crate::hir_analyses::relational::domain::ty_facts::class_of;
use crate::hir_analyses::relational::interproc::size_effect::{
    length_bits_by_class, size_field_by_class,
};

/// What a synthesised length-guard needs to *emit* a read of a container
/// parameter's length: its class, the field holding the length, and the width
/// the accessor returns it at.
///
/// Deliberately separate from the relational entry facts. Bundling the two
/// caps the interprocedural tier at one relation — a size bound between one
/// pair of parameters — because the carrier of the *fact* would also have to
/// carry the *codegen shape*. A relation is a relation; this is type metadata,
/// looked up from the parameter's declared type.
#[derive(Clone, Copy)]
pub(crate) struct RecvMeta {
    pub(crate) class: TypeId,
    pub(crate) field: u32,
    pub(crate) len_bits: u32,
}

/// Per function, per parameter position, the [`RecvMeta`] of a length-exposing
/// container parameter (`None` for anything else).
pub(crate) fn receiver_meta(program: &HirProgram) -> HashMap<FunctionId, Vec<Option<RecvMeta>>> {
    let size_fields = size_field_by_class(program);
    let len_bits = length_bits_by_class(program);
    program
        .iter_user_functions()
        .map(|f| {
            let per_param = f
                .params
                .iter()
                .map(|p| {
                    let class = class_of(&p.ty)?;
                    Some(RecvMeta {
                        class,
                        field: *size_fields.get(&class)?,
                        len_bits: *len_bits.get(&class)?,
                    })
                })
                .collect();
            (f.id, per_param)
        })
        .collect()
}
