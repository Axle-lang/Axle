//! The three passes that turn a program into a module, in the order they run.
//!
//! Entry: a freshly built [`ProgramCodegen`]. Exit: every user type and
//! function signature is declared, the function table is frozen, and every
//! body this unit owns is emitted; or every refusal the passes raised.
//!
//! The two declaration passes accumulate their errors instead of stopping at
//! the first, so one bad type does not hide the other signature errors, and the
//! body pass is skipped when either failed: emitting against partial
//! declarations only spawns follow-on errors.

use axle_hir::query::indices::TypeIndices;

use axle_codegen_llvm_kernel::module::GlobalScope;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::{decl_types, functions, shared_state, units};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Lower the whole program into the module this carrier owns.
    ///
    /// On `Err` the module is partial and must not be taken with `into_module`;
    /// that is checked by the caller, not by the type system.
    pub(crate) fn compile(&mut self) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();
        errors.extend(self.declare_types());
        errors.extend(self.declare_signatures());
        if !errors.is_empty() {
            return Err(errors);
        }

        // Valid only once both declaration passes have succeeded.
        self.indices = TypeIndices::compute(self.hir);

        // The body pass reads the function table; it must not grow.
        self.mcg.freeze();

        let errors = self.emit_bodies();
        if !errors.is_empty() {
            return Err(errors);
        }

        self.define_shared_state()
    }

    /// Pass 1: an LLVM struct type for every user type.
    fn declare_types(&mut self) -> Option<CodegenError> {
        let hir = self.hir;
        decl_types::declare_all(self, hir).err()
    }

    /// Pass 2: every function signature, reported even when the type pass
    /// failed. A bad struct shape re-surfaces here, but the other signatures
    /// are still useful to the user.
    fn declare_signatures(&mut self) -> Vec<CodegenError> {
        let hir = self.hir;
        let mut errors = Vec::new();
        for (index, function) in hir.functions.iter().enumerate() {
            if let Err(error) = functions::declare(self, index, function) {
                errors.push(error);
            }
        }
        errors
    }

    /// Pass 3: the bodies, except those `units::emits_a_body` declines (an
    /// extern declaration whose implementation links in, a generic template
    /// whose instances are the reachable bodies) and those another codegen unit
    /// owns. Pass 2 declared every signature, so a call to one of those lowers
    /// against a `declare` the linker resolves.
    fn emit_bodies(&mut self) -> Vec<CodegenError> {
        let hir = self.hir;
        let mut errors = Vec::new();
        for (index, function) in hir.functions.iter().enumerate() {
            if !units::emits_a_body(function) || !self.opts.unit.bodies.emits(index) {
                continue;
            }
            if let Err(error) = functions::emit_body(self, function) {
                errors.push(error);
            }
        }
        errors
    }

    /// The module-scope state the whole binary shares, defined once by the
    /// unit that owns it.
    fn define_shared_state(&mut self) -> Result<(), Vec<CodegenError>> {
        match self.opts.unit.shared_state {
            GlobalScope::BinaryOwner => shared_state::define_owned(self).map_err(|e| vec![e]),
            GlobalScope::Module | GlobalScope::BinaryImport => Ok(()),
        }
    }
}
