//! What a synthesised length-guard needs to *emit* a read of a container
//! parameter's length — type metadata, kept apart from the relational entry facts.
//!
//! **Entry**: a program. **Exit**: per function and parameter position, a
//! [`LengthAccessor`] for a length-exposing container parameter, `None` for
//! anything else.

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use crate::hir_analyses::relational::domain::ty_facts::class_of;
use crate::hir_analyses::relational::interproc::size_effect::{LengthAccessor, LengthTable};

/// Per function, per parameter position, the [`LengthAccessor`] of a
/// length-exposing container parameter (`None` for anything else).
///
/// The payload is [`LengthAccessor`] — the very type the size-effect recognition
/// produces — rather than a second struct with the same three fields. The
/// carrier is what matters: a length read needs the class, the field and the
/// width, and those are exactly what the recognition already named. Restating
/// them as a parallel type is a second place the same fact is spelled, and the
/// two drift the day one of the three gains a meaning.
///
/// The query is deliberately separate from the relational entry facts: bundling
/// the two would cap the interprocedural tier at one relation, because the
/// carrier of the *fact* would also have to carry the *codegen shape*. A relation
/// is a relation; this is type metadata, looked up from the parameter's declared
/// type.
pub(crate) fn receiver_meta(
    program: &HirProgram,
) -> HashMap<FunctionId, Vec<Option<LengthAccessor>>> {
    let lengths = LengthTable::build(program);
    program
        .iter_user_functions()
        .map(|f| {
            let per_param = f
                .params
                .iter()
                .map(|p| {
                    let class = class_of(&p.ty)?;
                    Some(LengthAccessor {
                        class,
                        field: lengths.size_field(class)?,
                        len_bits: lengths.bits(class)?,
                    })
                })
                .collect();
            (f.id, per_param)
        })
        .collect()
}
