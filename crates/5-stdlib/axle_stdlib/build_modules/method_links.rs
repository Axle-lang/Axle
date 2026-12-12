//! A stdlib class method never carries a link symbol.
//!
//! An importer finds the owner of an imported function by the symbol the
//! export names: the `link_symbol` when the declaration states one, the module
//! mangling otherwise. For a **method** the importer synthesises its own symbol
//! (`mangle_method`) and ignores the export's `link_symbol`, so a method that
//! carried `@link` would be looked up under a symbol nobody registered, and the
//! `@wait(parks)` fact it exports would never reach its callers.
//!
//! No method carries one today. This module is what keeps it that way: the
//! build refuses the first one, with an error that names it, instead of
//! shipping a metadata blob whose wait facts silently stop propagating.
//!
//! Depends on `axle_hir` alone, so the integration test compiles the same file
//! the build script does.
//!
//! Entry: the functions a module declares itself. Exit: `Ok`, or the first
//! method carrying a link symbol.

use std::fmt;

use axle_hir::program::HirFunction;

/// A class method that states a link symbol of its own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LinkedMethod {
    /// The method's HIR name (`Class.method`).
    pub(crate) method: String,
    /// The symbol it carries.
    pub(crate) link_symbol: String,
}

impl fmt::Display for LinkedMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "axle_stdlib build: the class method `{}` carries the link symbol `{}`, \
             but an importer synthesises a method's symbol from its module and class \
             and never reads the export's `link_symbol`. Its `@wait` fact would not \
             reach its callers. Declare the binding on a free function, or teach the \
             importer's method synthesis to honour `link_symbol` first.",
            self.method, self.link_symbol,
        )
    }
}

impl std::error::Error for LinkedMethod {}

/// [`refuse_linked_methods`] over a module's lowered `functions`, narrowed to
/// the ones `owns` accepts by HIR name. The narrowing is the guard's other
/// half: a method an importer synthesised into the module is not the module's
/// own declaration and must not be refused for its owner's symbol.
pub(crate) fn refuse_linked_own_methods(
    functions: &[HirFunction],
    owns: impl Fn(&str) -> bool,
) -> Result<(), LinkedMethod> {
    refuse_linked_methods(functions.iter().filter(|f| owns(&f.name)))
}

/// `Ok` when none of `own` is a class method carrying a link symbol.
///
/// `own` is the module's own declarations: a method an importer synthesised
/// into the module carries its owner's symbol by design and is not one of them.
pub(crate) fn refuse_linked_methods<'a>(
    own: impl IntoIterator<Item = &'a HirFunction>,
) -> Result<(), LinkedMethod> {
    let linked = own
        .into_iter()
        .filter(|f| f.kind.class().is_some())
        .find_map(|f| {
            f.link_symbol.as_ref().map(|symbol| LinkedMethod {
                method: f.name.clone(),
                link_symbol: symbol.clone(),
            })
        });
    match linked {
        Some(method) => Err(method),
        None => Ok(()),
    }
}
