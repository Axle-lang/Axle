//! How a function binds outside its module, as its declaration says: the
//! `@wait` and `@link` it states, read as one value.
//!
//! Two readers need exactly these two facts from one declaration — lowering,
//! which stamps them on the `HirFunction` (`function::declared`), and the
//! stdlib build's prediscovery, which exports them to sibling modules before
//! any module is lowered (`pre_passes::declared_bindings`). Both take them from
//! [`DeclaredBinding::from_resolved`], so the export and the stamp cannot read
//! one declaration two ways.

use axle_hir_core::verdict::Wait;

use axle_ast::declaration::LINK_SYMBOL;

use axle_sema_kernel::annotation::Resolved;

use super::{axis, LINK, WAIT};

/// What a declaration's `@wait` and `@link` say about how it binds.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeclaredBinding {
    /// From `@wait(parks)`: whether calling this native may park its caller's
    /// task, which nothing but the declaration can say. `Returns` when none is
    /// written — always, in a program, whose vocabulary has no `@wait`.
    pub wait: Wait,
    /// The symbol `@link(symbol = …)` binds the function to in place of the
    /// standard mangling. Only a top-level function carries one: on a method
    /// the table refuses `@link`, a method's symbol being its type's mangling.
    pub link_symbol: Option<String>,
}

impl DeclaredBinding {
    /// The binding the values `resolved` states. A refused annotation states
    /// nothing, so it binds by the default.
    pub(crate) fn from_resolved(resolved: &Resolved<'_>) -> Self {
        Self {
            wait: axis(resolved, WAIT).unwrap_or_default(),
            link_symbol: resolved.field(LINK, LINK_SYMBOL).map(str::to_string),
        }
    }
}
