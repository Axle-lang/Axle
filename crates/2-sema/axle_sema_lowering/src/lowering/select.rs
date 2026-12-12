//! What a source is allowed to say and which of its declarations this build
//! compiles, decided before a single name is registered.

use std::borrow::Cow;

use axle_ast::program::Program;

use super::LoweringOptions;
use crate::hir_builder::pre_passes::{annotation_check, target_filter};
use crate::SemanticError;

impl LoweringOptions {
    /// Refuse any unknown `@<name>`, then drop the declarations this build's
    /// target does not select.
    ///
    /// The one door for every entry path, so one source cannot compile to two
    /// programs. The vocabulary check reads the *unfiltered* `ast`: a
    /// misspelling is wrong on every target. It reads the options lowering
    /// reads, so the vocabulary a refusal is judged against and the target a
    /// declaration is selected for are the ones every lowering after it sees.
    #[must_use]
    pub fn vet_and_select<'a>(&self, ast: &'a Program) -> (Cow<'a, Program>, Vec<SemanticError>) {
        let mut errors = annotation_check::check(ast, self.annotations());
        let (filtered, target_errors) = target_filter::apply(ast, &self.target_facts);
        errors.extend(target_errors);
        (filtered, errors)
    }
}
