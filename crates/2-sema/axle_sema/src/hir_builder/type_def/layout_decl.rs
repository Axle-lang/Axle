//! The layout a type declaration *promises* — read once, at the single
//! point the declaration is seen.
//!
//! Pipeline role: called by the class and struct lowerers with what the
//! source wrote (the `extern "<abi>"` marker, the annotations above it)
//! and recorded on [`axle_hir::HirProgram::layout_repr`]. Entry: an AST
//! declaration. Exit: either an entry in that table, or none — and
//! *none* is the answer for every ordinary type, which is why the table
//! names only the types whose arrangement is a promise to something
//! outside the program.
//!
//! Deciding here rather than at each pass is what keeps the two readers
//! (`field_layout`, `field_inline`) from re-deriving the answer from a
//! shape that no longer carries the marker.

use axle_ast::{has_marker, Annotation, ExternAbi};
use axle_diagnostics::Span;
use axle_hir::{LayoutRepr, TypeId};

use crate::error::SemanticError;
use crate::hir_builder::annotation::PACKED;
use crate::hir_builder::ctx::LowerCtx;

/// Record the layout `name` declares, if it declares one.
///
/// `@packed` without the marker is **E0751** and records nothing: padding
/// is only observable to something outside the program reading the bytes,
/// so without the marker the annotation costs density for no audience.
/// Refusing rather than silently honouring it keeps one meaning for the
/// word — a packed record is a record something is reading.
pub(in crate::hir_builder) fn record_declared_layout(
    ctx: &mut LowerCtx,
    id: TypeId,
    name: &str,
    extern_abi: Option<ExternAbi>,
    annotations: &[Annotation],
    span: Span,
) {
    let packed = has_marker(annotations, PACKED);
    let Some(abi) = extern_abi else {
        if packed {
            ctx.errors
                .push(SemanticError::packed_without_extern(name, span));
        }
        return;
    };
    // One ABI today, and the match is exhaustive so a second one has to
    // answer this question rather than inherit C's answer by default.
    let repr = match abi {
        ExternAbi::C if packed => LayoutRepr::CPacked,
        ExternAbi::C => LayoutRepr::C,
    };
    ctx.program.layout_repr.insert(id, repr);
}
