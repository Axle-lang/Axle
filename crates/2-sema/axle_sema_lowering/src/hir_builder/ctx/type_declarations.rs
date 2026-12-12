//! The doors onto what the program declares for itself, and onto the `TypeId`
//! a top-level type declaration was given.
//!
//! Pipeline role: the prelude is injected **before any crate is read**, so it
//! must not offer a name the program declares — [`LowerCtx::owns_prelude_type`]
//! is what `synthesis::synthesize_prelude` filters its candidates with. And a
//! declaration whose name the **library** already holds is refused:
//! [`LowerCtx::reserve_declared_type`] (pass 1) decides that and
//! [`LowerCtx::declared_type_id`] (pass 3) reads the decision rather than
//! asking again.
//!
//! Entry: the prelude's candidate list, or the AST declaration being reserved
//! or lowered. Exit: an id, `None` for a declaration that is not this pass's to
//! lower, and a diagnostic on `ctx.errors` for a refusal or for a reservation
//! that never happened.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;

use axle_hir::program::DeclaredKind;

use super::LowerCtx;
use crate::error::msg::internal::pre_pass_label;
use crate::error::SemanticError;

impl LowerCtx {
    /// Publish the type names the program declares at top level, collected
    /// from the ASTs before the prelude is materialised. The one writer of
    /// `declared_types`.
    ///
    /// One set over the whole program, not one per crate: the prelude is
    /// materialised once, ahead of every crate, and so is what it declines.
    pub(crate) fn set_declared_types(&mut self, names: HashSet<String>) {
        self.declared_types = names;
    }

    /// `true` if the program declares `name` itself while the prelude would
    /// otherwise provide it — so the prelude must not be injected under that
    /// name, and the declaration is what it means.
    ///
    /// Read by `synthesis::synthesize_prelude` and nowhere else, which is the
    /// point: it filters the names the prelude *offers*, not the ones a library
    /// class needs. A program declaring `Process` still gets the library's
    /// `Process` materialised if `ProcessBuilder` names it in its own
    /// definition — and then reads the `E0003` any duplicate earns, rather than
    /// a `Process` that means two different types in one program.
    ///
    /// The stdlib build is excluded, because it is where the prelude comes
    /// from: a module there declaring `Console` is *declaring the library*, not
    /// spending a word of it, and the class-ids that build assigns are the ones
    /// baked into the shipped bitcode.
    pub(crate) fn owns_prelude_type(&self, name: &str) -> bool {
        !self.opts.is_stdlib_module && self.declared_types.contains(name)
    }

    /// Does `name` resolve to a class the library synthesised, so a declaration
    /// under it cannot have the name?
    ///
    /// The test is on the **id**, not on the spelling: the same name may name
    /// the library's class and the program's own, and which one a declaration
    /// competes with is exactly what "resolves to a class of the library's"
    /// says. A name the program took for itself — a prelude name the library
    /// left to it ([`Self::owns_prelude_type`]) — resolves to the program's
    /// class and answers `false` here.
    ///
    /// What this refuses is a name the program has already lost: one an
    /// explicit `use` brought in, or one a *library class* names in its own
    /// definition — the prelude offers neither.
    ///
    /// Read by [`Self::reserve_declared_type`] alone. Pass 3 asks whether the
    /// declaration was refused ([`Self::declared_type_id`]), not this: the
    /// verdict is taken once.
    pub(crate) fn library_owns_type_name(&self, name: &str) -> bool {
        // Inside the library this is the module declaring the name, not a
        // program competing for it: the metadata is what the build produces.
        if self.opts.is_stdlib_module {
            return false;
        }
        self.naming
            .ids
            .lookup_type(name)
            .is_some_and(|id| self.program.stdlib_classes.contains(&id))
    }

    /// Reserve the `TypeId` a type declaration takes — a real slot up-front, so
    /// a lazily-synthesised type cannot `push_type` onto it — or `None` and the
    /// `E0003` it deserves when the library holds the name.
    ///
    /// The reservation carries the **declared kind**, and that is load-bearing:
    /// pass 3 walks declarations in source order, so while declaration *k* is
    /// lowered every type declared after it is still a reservation, and a rule
    /// that asks "is this an enum / a class / a trait" gets its answer from
    /// here: `b as i32` on an enum declared below is a valid cast, and a
    /// brace-initialised class declared below is refused (an object cannot be
    /// built without its runtime type tag). What it does **not** carry is contents, and
    /// `HirProgram::resolved_def` is what stops those being read off it.
    ///
    /// Nothing is reserved for a refused name: the slot would not be the one
    /// the name resolves to, and every member filed under it would answer to a
    /// class no reference reaches. The refusal is **recorded**, so pass 3 reads
    /// it instead of deriving it a second time.
    pub(crate) fn reserve_declared_type(
        &mut self,
        kind: DeclaredKind,
        name: &str,
        span: Span,
    ) -> Option<TypeId> {
        if self.library_owns_type_name(name) {
            self.err(SemanticError::duplicate_declaration(name, span));
            self.naming.ids.refuse_type_name(name);
            return None;
        }
        Some(self.program.reserve_type(kind, name, span))
    }

    /// The `TypeId` pass 1 reserved for a type declaration, or `None` when this
    /// pass must leave the declaration alone.
    ///
    /// Two verdicts, and *this* is where they are read: pass 1 registered
    /// nothing (`E0001`, a compiler bug), or it refused the declaration and
    /// recorded the refusal — in which case the name still resolves, to the
    /// library's class, and lowering the declaration over that class is exactly
    /// the corruption to avoid.
    pub(crate) fn declared_type_id(
        &mut self,
        name: &str,
        kind: DeclaredKind,
        span: Span,
    ) -> Option<TypeId> {
        if self.naming.ids.type_name_refused(name) {
            return None;
        }
        let Some(id) = self.naming.ids.lookup_type(name) else {
            self.err(SemanticError::pre_pass_missing(
                &pre_pass_label::type_decl(kind, name),
                span,
            ));
            return None;
        };
        Some(id)
    }
}
