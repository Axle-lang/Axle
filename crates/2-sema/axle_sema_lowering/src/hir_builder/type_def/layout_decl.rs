//! The layout a type declaration *promises* — read once, at the single
//! point the declaration is seen.
//!
//! Pipeline role: called by the class and struct lowerers with what the
//! source wrote (the `extern "<abi>"` marker, the annotations above it)
//! and recorded on [`axle_hir::program::HirProgram::layout_repr`].
//!
//! Entry: an AST declaration. Exit: either an entry in that table, or none —
//! and *none* is the answer for every ordinary type, which is why the table
//! names only the types whose arrangement is a promise to something outside the
//! program.
//!
//! Deciding here rather than at each pass is what keeps the two readers
//! (`field_layout`, `field_inline`) from re-deriving the answer from a
//! shape that no longer carries the marker.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{LayoutRepr, RecordPacking};

use axle_ast::declaration::{Annotation, ExternAbi};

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

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::LayoutRepr;

    use axle_hir::program::{HirProgram, HirTypeDef};

    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    /// The layout the declaration of struct `name` recorded, if it recorded one.
    fn layout_of(program: &HirProgram, name: &str) -> Option<LayoutRepr> {
        let (id, _) = program
            .types
            .iter()
            .find(|(_, def)| matches!(def, HirTypeDef::Struct { name: n, .. } if n == name))?;
        program.layout_repr.get(id).copied()
    }

    /// `@layout(packed)` without the `extern` marker is refused, and records nothing:
    /// the refusal is the only thing the annotation can do on its own.
    #[test]
    fn test_layout_decl_packed_without_extern_is_refused_and_records_nothing() {
        let (program, errors) = analyze_code_recovering(
            "@layout(packed)\nstruct Hdr { magic : u16; size : u32; }\nfn main() : i32 { return 0; }\n",
        );
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0751),
            "{errors:?}"
        );
        assert_eq!(layout_of(&program, "Hdr"), None);
    }

    /// The marker plus `@layout(packed)` records the packed C arrangement, and no
    /// refusal is raised for a record that makes the promise it needs.
    #[test]
    fn test_layout_decl_packed_extern_record_records_cpacked() {
        let (program, errors) = analyze_code_recovering(
            "@layout(packed)\nextern \"C\" struct Hdr { magic : u16; size : u32; }\nfn main() : i32 { return 0; }\n",
        );
        assert!(
            !errors.iter().any(|e| e.code == ErrorCode::E0751),
            "{errors:?}"
        );
        assert_eq!(layout_of(&program, "Hdr"), Some(LayoutRepr::CPacked));
    }

    #[test]
    fn test_layout_decl_extern_record_without_packed_records_c() {
        let (program, _) = analyze_code_recovering(
            "extern \"C\" struct Hdr { magic : u16; size : u32; }\nfn main() : i32 { return 0; }\n",
        );
        assert_eq!(layout_of(&program, "Hdr"), Some(LayoutRepr::C));
    }

    #[test]
    fn test_layout_decl_plain_struct_records_no_layout() {
        let (program, _) = analyze_code_recovering(
            "struct Hdr { magic : u16; size : u32; }\nfn main() : i32 { return 0; }\n",
        );
        assert_eq!(layout_of(&program, "Hdr"), None);
    }
}
