//! Where an annotation can sit: every kind of declaration, a method, a field.
//!
//! The engine checks each annotation's admitted sites against the one it was
//! written on; this is the one place a declaration is classified into a site,
//! so the checker and every reader classify it alike.

use axle_ast::{Declaration, DeclarationKind, ExternLink, FunctionDecl};

/// A place an `@<name>(…)` is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Site {
    /// A function with a body — Axle's own, or one exported to C.
    Function,
    /// An `extern "C" fn` with no body: a symbol defined elsewhere.
    ForeignFunction,
    /// A method of a class, exception, struct or enum.
    Method,
    Class,
    Struct,
    Exception,
    Enum,
    Trait,
    /// A top-level `let` / `const`.
    Global,
    TypeAlias,
    Use,
    /// A field of a class, exception or struct.
    Field,
    /// An `extern "<abi>" from "<lib>" { … }` block, before its first member.
    /// A site of its own because what is written there is said of every
    /// member at once: a selection (`@target`) means that, a binding
    /// (`@link(symbol = …)`) names one declaration and would silently name
    /// them all.
    ExternBlock,
}

impl Site {
    /// The site a top-level declaration's own annotations sit on.
    pub(crate) fn of(decl: &Declaration) -> Site {
        match &decl.kind {
            DeclarationKind::Function(f) => Site::of_function(f),
            DeclarationKind::Variable(_) => Site::Global,
            DeclarationKind::Struct(_) => Site::Struct,
            DeclarationKind::Class(_) => Site::Class,
            DeclarationKind::Exception(_) => Site::Exception,
            DeclarationKind::Trait(_) => Site::Trait,
            DeclarationKind::Enum(_) => Site::Enum,
            DeclarationKind::TypeAlias(_) => Site::TypeAlias,
            DeclarationKind::Use(_) => Site::Use,
        }
    }

    /// The site a top-level function's annotations sit on: foreign when it
    /// imports a symbol defined elsewhere.
    pub(crate) fn of_function(f: &FunctionDecl) -> Site {
        match f.extern_link {
            Some(ExternLink::Import(_)) => Site::ForeignFunction,
            Some(ExternLink::Export(_)) | None => Site::Function,
        }
    }

    /// The site as a diagnostic names it.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Site::Function => "a function",
            Site::ForeignFunction => "a foreign function",
            Site::Method => "a method",
            Site::Class => "a class",
            Site::Struct => "a struct",
            Site::Exception => "an exception",
            Site::Enum => "an enum",
            Site::Trait => "a trait",
            Site::Global => "a global",
            Site::TypeAlias => "a type alias",
            Site::Use => "a `use`",
            Site::Field => "a field",
            Site::ExternBlock => "an `extern` block",
        }
    }
}
