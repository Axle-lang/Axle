//! The methods and fields a declaration holds besides its own annotations.
//!
//! Which members a declaration carries is one fact, enumerated once here for
//! every walk that reads a member's annotations: the pass that judges them
//! (`pre_passes::annotation_check`), the one that acts on `@target`
//! (`pre_passes::target_filter`) and the stdlib prediscovery's reading
//! (`pre_passes::declared_bindings`). A member one of them missed would be an
//! annotation another judged and nobody honoured — which is why a `when`
//! block's methods are enumerated here with the class's own.

use axle_ast::declaration::{Annotation, ClassMember, Declaration, DeclarationKind, FunctionDecl};

/// A method, with the type it is declared on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Method<'a> {
    /// The class, exception, struct or enum the method belongs to — the first
    /// half of the name it lowers under.
    pub(crate) owner: &'a str,
    /// The declaration: its annotations, and the `extern_link` that classifies
    /// it bodied or foreign ([`Site::of_method`](super::Site::of_method)).
    pub(crate) decl: &'a FunctionDecl,
}

/// Every method of `decl`: a class's (its `when` blocks' included), an
/// exception's, a struct's and an enum's. A trait's methods carry none.
pub(crate) fn methods(decl: &Declaration) -> Vec<Method<'_>> {
    let (owner, methods): (&str, Vec<&FunctionDecl>) = match &decl.kind {
        DeclarationKind::Class(c) => (
            c.name.as_str(),
            class_methods(&c.members)
                .chain(c.when_blocks.iter().flat_map(|w| &w.methods))
                .collect(),
        ),
        DeclarationKind::Exception(e) => (e.name.as_str(), class_methods(&e.members).collect()),
        DeclarationKind::Struct(s) => (s.name.as_str(), s.methods.iter().collect()),
        DeclarationKind::Enum(e) => (e.name.as_str(), e.methods.iter().collect()),
        DeclarationKind::Function(_)
        | DeclarationKind::Variable(_)
        | DeclarationKind::Trait(_)
        | DeclarationKind::Impl(_)
        | DeclarationKind::TypeAlias(_)
        | DeclarationKind::Use(_) => return Vec::new(),
    };
    methods
        .into_iter()
        .map(|f| Method { owner, decl: f })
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
        | DeclarationKind::Impl(_)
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
