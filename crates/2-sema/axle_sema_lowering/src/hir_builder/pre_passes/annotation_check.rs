//! Every `@<name>(…)` in the program, held to its spec: the one place an
//! annotation is judged against its own table.
//!
//! Pipeline role: runs on the unfiltered AST before any name is registered
//! (`LoweringOptions::vet_and_select`), under the vocabulary the compilation
//! names. The table lives in `hir_builder::annotation`; this is the walk over
//! every site, enumerated by `annotation::members` as `target_filter` and
//! `declared_bindings` enumerate them. What it refuses no lowering reads: they
//! resolve through the same engine, under the same vocabulary.
//!
//! Sites with no annotation list (constructor, destructor, `when` header, trait
//! member) are refused by the parser, so none reaches this walk unchecked.
//!
//! A member of an `extern … from` block carries the block's annotations ahead
//! of its own (`ExternBlockOrigin::block_annotation_count` says how many). The
//! two layers are two sites: the block's are held to [`Site::ExternBlock`], the
//! member's to its own, so a member's `@target` beside the block's is a
//! narrowing — `target_filter` requires both — and not one annotation written
//! twice.

use axle_ast::declaration::{Declaration, DeclarationKind};
use axle_ast::program::Program;

use crate::hir_builder::annotation::{self, field_annotations, methods, Site, Vocabulary};
use crate::SemanticError;

/// Every refusal the annotations in `ast` earn under `vocabulary`, in source
/// order.
pub(crate) fn check(ast: &Program, vocabulary: Vocabulary) -> Vec<SemanticError> {
    let mut errors = Vec::new();
    for decl in &ast.declarations {
        errors.extend(check_declaration(decl, vocabulary));
        for method in methods(decl) {
            let site = Site::of_method(method.decl);
            errors.extend(annotation::check(
                &method.decl.annotations,
                site,
                vocabulary,
            ));
        }
        for fields in field_annotations(decl) {
            errors.extend(annotation::check(fields, Site::Field, vocabulary));
        }
    }
    SemanticError::drop_repeats(&mut errors, 0);
    errors
}

/// The refusals a declaration's own annotation list earns — split in two for
/// a block member, whose block layer is met once per member and reported once
/// by [`SemanticError::drop_repeats`].
fn check_declaration(decl: &Declaration, vocabulary: Vocabulary) -> Vec<SemanticError> {
    let block_layer = match &decl.kind {
        DeclarationKind::Function(f) => f
            .extern_from
            .as_ref()
            .map_or(0, |origin| origin.block_annotation_count),
        DeclarationKind::Variable(_)
        | DeclarationKind::Struct(_)
        | DeclarationKind::Class(_)
        | DeclarationKind::Exception(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Impl(_)
        | DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => 0,
    };
    let (block, own) = decl
        .annotations
        .split_at(block_layer.min(decl.annotations.len()));
    let mut errors = annotation::check(block, Site::ExternBlock, vocabulary);
    errors.extend(annotation::check(own, Site::of(decl), vocabulary));
    errors
}

#[cfg(test)]
#[path = "annotation_check_tests.rs"]
mod tests;
