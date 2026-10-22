//! Iterators over the function table that skip the bodies a pass must not
//! read or rewrite.
//!
//! Each filter is a predicate on [`HirFunction`] (`is_native`,
//! `is_rewritable_body`, `is_source_body`), so a pass names the question it asks
//! instead of repeating the boilerplate `continue`.

use crate::program::{HirFunction, HirProgram};

impl HirProgram {
    /// Iterate user-defined (non-native) functions by shared borrow.
    /// Every sema analysis/check that skips `is_native` fns can drop
    /// its `for f in &program.functions { if f.is_native { continue } }`
    /// boilerplate and use this filter directly.
    pub fn iter_user_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| !f.is_native)
    }

    /// Mutable counterpart of [`Self::iter_user_functions`] — same
    /// `is_native` skip semantics.
    pub fn iter_user_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| !f.is_native)
    }

    /// Iterate the functions [`HirFunction::is_rewritable_body`] admits, for a
    /// pass that rewrites every one of them or stamps a fact about each.
    pub fn iter_rewritable_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| f.is_rewritable_body())
    }

    /// Iterate the functions [`HirFunction::is_source_body`] admits, for an
    /// analysis that reads each body as the source's control flow.
    pub fn iter_source_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| f.is_source_body())
    }

    /// Mutable counterpart of [`Self::iter_source_functions`].
    pub fn iter_source_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| f.is_source_body())
    }
}
