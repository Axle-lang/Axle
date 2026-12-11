//! Which module a written path names, and what kind of thing a name is in it.

use crate::schema::{StdlibMetadata, StdlibModule};

/// What kind of declaration a stdlib module holds under a name.
///
/// Only the kinds a *type reference* can resolve to: a free function is
/// reached by call, never by this question.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StdlibKind {
    /// A `class` — synthesised as a `HeapOwned(User(id))` reference type.
    Class,
    /// A `trait` — a contract, not an allocation.
    Trait,
    /// A `struct`, `enum` or `type` alias.
    Type,
    /// A module-level `pub const` — a value, registered as a global rather
    /// than synthesised as a type.
    Const,
}

/// Does `module` declare `name` in any of the five namespaces a `use` leaf can
/// land in? Asked as one question because the syntax asks it as one: nothing
/// in `use std::io::File;` says whether `File` is a class, a type, a trait, a
/// function or a constant, and the import binds the name either way.
pub(super) fn exports_named(module: &StdlibModule, name: &str) -> bool {
    module.hir.functions.iter().any(|f| f.name == name)
        || module.hir.classes.iter().any(|c| c.name == name)
        || module.hir.types.iter().any(|t| t.name == name)
        || module.hir.traits.iter().any(|t| t.name == name)
        || module.hir.consts.iter().any(|c| c.name == name)
}

impl StdlibMetadata {
    /// Resolve a written module path to the on-disk one, so a short spelling
    /// (`use std::math;`) reaches a module the layout files thematically
    /// (`std/numeric/math`).
    ///
    /// **Derived from the module list, not from a table of pairs.** One rule
    /// covers every short spelling — a module is reachable by its last segment
    /// under its own root — and a rule has no gap for a new module to fall
    /// into. A written-out table does: the module ships with no short spelling
    /// until someone remembers to add a line, and nothing says one is missing.
    ///
    /// Answers the input unchanged when it already names a module, when nothing
    /// matches, or when **more than one** module shares the stem: an ambiguous
    /// short spelling resolves to nothing rather than to whichever came first,
    /// so it fails as the unresolved name it is (E0014).
    ///
    /// A candidate *below* the written path is not a match either. `a/b` and a
    /// module `a/b/b` share the stem `b`, and answering the child would turn a
    /// namespace into one of its own members — a `use a::b;` reaching somewhere
    /// nobody wrote. The stdlib build collapses that shape before it gets here
    /// (`axle/lang/lang.axle` is the module `std/lang`), which is why the case
    /// is a guard rather than a bug: this rule does not depend on it having
    /// done so.
    pub fn canonical_module_path<'a>(&'a self, written: &'a str) -> &'a str {
        if self.modules.iter().any(|m| m.path == written) {
            return written;
        }
        let Some((root, stem)) = written.rsplit_once('/') else {
            return written;
        };
        let (prefix, suffix) = (format!("{root}/"), format!("/{stem}"));
        let below = format!("{written}/");
        let mut matches = self.modules.iter().filter(|m| {
            m.path.starts_with(&prefix) && m.path.ends_with(&suffix) && !m.path.starts_with(&below)
        });
        match (matches.next(), matches.next()) {
            (Some(only), None) => only.path.as_str(),
            _ => written,
        }
    }
}
