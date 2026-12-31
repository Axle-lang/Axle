//! The crate each class belongs to, which a synthesised function's symbol is mangled with.
//!
//! A class definition does not carry it, so it is read from the functions bound to the class.
//!
//! Entry: every method, constructor and destructor the source declares is on the program.
//! Exit: an answer for every class.

use std::collections::HashMap;

use axle_hir_core::ids::{CrateId, TypeId};

use axle_hir::program::HirProgram;

/// The crate of every class that has a function.
pub(super) struct ClassCrates {
    crates: HashMap<TypeId, CrateId>,
}

impl ClassCrates {
    pub(super) fn of(program: &HirProgram) -> Self {
        let mut crates = HashMap::new();
        for function in &program.functions {
            if let Some(class) = function.kind.class() {
                crates.entry(class).or_insert(function.crate_id);
            }
        }
        Self { crates }
    }

    /// The crate of `class`. One with no function names none, and is taken to belong to the
    /// crate being compiled.
    pub(super) fn crate_of(&self, class: TypeId) -> CrateId {
        self.crates.get(&class).copied().unwrap_or(CrateId::ROOT)
    }
}
