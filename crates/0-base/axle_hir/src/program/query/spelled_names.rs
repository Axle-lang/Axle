//! The names an author wrote — what a tool offers back as a spelling.
//!
//! A function, a parameter and a local each carry a name, and so do the
//! synthesised constructors, destructors and desugaring temporaries nobody
//! typed. Entry: a built program. Exit: only names that can appear in source.

use axle_hir_core::naming;

use crate::program::{HirFunction, HirProgram};

impl HirFunction {
    /// This function's own name, then its parameters', then its locals' — every
    /// name a reader could have written inside it, internal ones included.
    pub fn declared_names(&self) -> impl Iterator<Item = &String> {
        let params = self.params.iter().map(|param| &param.name);
        let locals = self.locals.iter().map(|local| &local.name);
        std::iter::once(&self.name).chain(params).chain(locals)
    }
}

impl HirProgram {
    /// Every name an author wrote, with repeats: the functions' own names and
    /// the parameters and locals inside them, minus the synthesised functions
    /// and the compiler-internal names.
    pub fn spelled_names(&self) -> impl Iterator<Item = &String> {
        self.functions
            .iter()
            .filter(|function| !naming::is_synthetic_function(&function.name))
            .flat_map(HirFunction::declared_names)
            .filter(|name| !naming::is_internal(name))
    }
}
