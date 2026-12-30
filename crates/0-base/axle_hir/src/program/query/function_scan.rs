//! Iterators over the function table that skip the bodies a pass must not
//! read or rewrite.
//!
//! Each filter is a predicate on [`HirFunction`] (`is_native`,
//! `is_rewritable_body`, `is_source_body`), so a pass names the question it asks
//! instead of repeating the boilerplate `continue`.

use crate::program::{HirFunction, HirProgram};

impl HirProgram {
    /// Iterate the functions whose body this build holds: not a native, which
    /// has none, and not a function no run can reach, which lost its own when
    /// it was stamped ([`axle_hir_core::verdict::Reach::Unreached`]). A check that walked the emptied
    /// body would refuse it for what it no longer says.
    pub fn iter_user_functions(&self) -> impl Iterator<Item = &HirFunction> {
        self.functions.iter().filter(|f| f.holds_a_body())
    }

    /// Iterate the bodies a run of this program may execute: those of
    /// [`Self::iter_user_functions`], without the templates its own instances replace.
    ///
    /// For a proof about what the whole program does to an object. A template calls
    /// through its bound, which names no body, so counting it would cast a doubt no run
    /// can confirm. The standard library keeps its templates: the programs that import
    /// one run what it says.
    pub fn iter_runnable_functions(&self) -> impl Iterator<Item = &HirFunction> {
        let runs = |f: &&HirFunction| self.is_stdlib_build || !self.is_template(f);
        self.iter_user_functions().filter(runs)
    }

    /// `true` for a body written in a parameter space nothing substituted: a method of an
    /// open generic, or a generic free function. Only its instances are emitted.
    pub fn is_template(&self, function: &HirFunction) -> bool {
        let class = function.kind.class();
        !function.type_params.is_empty() || class.is_some_and(|id| self.is_open_generic(id))
    }

    /// Mutable counterpart of [`Self::iter_user_functions`].
    pub fn iter_user_functions_mut(&mut self) -> impl Iterator<Item = &mut HirFunction> {
        self.functions.iter_mut().filter(|f| f.holds_a_body())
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
