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

use axle_ast::{Annotation, ExternAbi};
use axle_diagnostics::Span;
use axle_hir::{LayoutRepr, RecordPacking, TypeId};

use crate::error::SemanticError;
use crate::hir_builder::annotation::{self, Site, LAYOUT};
use crate::hir_builder::ctx::LowerCtx;

/// What a class or struct declaration says about its layout, read off the
/// declaration together.
pub(in crate::hir_builder) struct RecordDecl<'a> {
    pub(in crate::hir_builder) name: &'a str,
    pub(in crate::hir_builder) extern_abi: Option<ExternAbi>,
    pub(in crate::hir_builder) annotations: &'a [Annotation],
    /// [`Site::Class`] or [`Site::Struct`]: where the annotations are read.
    pub(in crate::hir_builder) site: Site,
    pub(in crate::hir_builder) span: Span,
}

/// Record the layout `record` declares, if it declares one.
///
/// Called at the two points a `class` / `struct` declaration is seen, because
/// that is where the annotations still are: a later pass could only re-derive
/// the layout from a shape that no longer carries the marker.
///
/// `@layout(packed)` without the marker is **E0751** and records nothing: padding
/// is only observable to something outside the program reading the bytes,
/// so without the marker the annotation costs density for no audience.
/// Refusing rather than silently honouring it keeps one meaning for the
/// word — a packed record is a record something is reading.
pub(in crate::hir_builder) fn record_declared_layout(
    ctx: &mut LowerCtx,
    id: TypeId,
    record: RecordDecl<'_>,
) {
    let resolved = annotation::read(record.annotations, record.site, ctx.opts.annotations());
    let packed = annotation::axis(&resolved, LAYOUT) == Some(RecordPacking::Packed);
    let Some(abi) = record.extern_abi else {
        if packed {
            ctx.errors.push(SemanticError::packed_without_extern(
                record.name,
                record.span,
            ));
        }
        return;
    };
    // The match is exhaustive, so a second ABI has to answer this question
    // rather than inherit C's answer by default.
    let repr = match abi {
        ExternAbi::C if packed => LayoutRepr::CPacked,
        ExternAbi::C => LayoutRepr::C,
    };
    ctx.program.layout_repr.insert(id, repr);
}
