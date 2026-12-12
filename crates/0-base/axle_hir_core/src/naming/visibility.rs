//! Who may name a declaration.

use serde::{Deserialize, Serialize};

/// Visibility of a class member or a module-level declaration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    #[default]
    Public,
    /// The source ladder's `pub(derived)`, carried across the blob.
    Derived,
    Private,
}

impl Visibility {
    /// The visibility a member's *name* declares under the language's
    /// convention: a `__`-prefixed **simple** name (past any `Class.` /
    /// `Class::` qualifier) is `Private` — rejected at any call site outside its
    /// own class — otherwise `Public`. This is the single derivation of
    /// method privacy from the name; the `HirFunctionBuilder` calls it once at
    /// build time to stamp `HirFunction::visibility`, so downstream analyses read
    /// the stamped field instead of re-parsing the name.
    pub fn of_member_name(name: &str) -> Self {
        match name.rsplit(['.', ':']).next() {
            Some(simple) if simple.starts_with("__") => Visibility::Private,
            _ => Visibility::Public,
        }
    }
}
