//! The annotation lists a declaration holds besides its own: one per method,
//! one per field.
//!
//! Where an `@<name>` may sit is one fact, read by the pass that judges every
//! annotation (`passes::annotation_check`) and by the one that acts on
//! `@target` (`passes::target_filter`). A member one of them missed would be
//! an annotation the other judged and nobody honoured — which is why a `when`
//! block's methods are enumerated here with the class's own.

use axle_ast::{Annotation, ClassMember, Declaration, DeclarationKind, FunctionDecl};

/// Every method's annotation list: a class's (its `when` blocks' included),
/// an exception's, a struct's and an enum's. A trait's methods carry none.
pub(crate) fn method_annotations(decl: &Declaration) -> Vec<&[Annotation]> {
    let methods: Vec<&FunctionDecl> = match &decl.kind {
        DeclarationKind::Class(c) => class_methods(&c.members)
            .chain(c.when_blocks.iter().flat_map(|w| &w.methods))
            .collect(),
        DeclarationKind::Exception(e) => class_methods(&e.members).collect(),
        DeclarationKind::Struct(s) => s.methods.iter().collect(),
        DeclarationKind::Enum(e) => e.methods.iter().collect(),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => Vec::new(),
    };
    methods
        .into_iter()
        .map(|f| f.annotations.as_slice())
        .collect()
}

/// Every field's annotation list: a class's, an exception's, a struct's.
pub(crate) fn field_annotations(decl: &Declaration) -> Vec<&[Annotation]> {
    match &decl.kind {
        DeclarationKind::Class(c) => class_fields(&c.members),
        DeclarationKind::Exception(e) => class_fields(&e.members),
        DeclarationKind::Struct(s) => s.fields.iter().map(|f| f.annotations.as_slice()).collect(),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Enum(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => Vec::new(),
    }
}

/// A class and an exception declare the same members, so they answer through
/// the same two readers.
fn class_methods(members: &[ClassMember]) -> impl Iterator<Item = &FunctionDecl> {
    members.iter().filter_map(|m| match m {
        ClassMember::Method(f) => Some(f),
        ClassMember::Field(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => None,
    })
}

fn class_fields(members: &[ClassMember]) -> Vec<&[Annotation]> {
    members
        .iter()
        .filter_map(|m| match m {
            ClassMember::Field(f) => Some(f.annotations.as_slice()),
            ClassMember::Method(_) | ClassMember::Constructor(_) | ClassMember::Destructor(_) => {
                None
            }
        })
        .collect()
}
