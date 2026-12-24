//! Functions the compiler invents once per key, however many sites ask for one.
//!
//! A worker thunk, a release or a reclaim is a function of a few facts of the
//! site asking for it, and of nothing else: two sites agreeing on them share one
//! body. The key is that list of facts.
//!
//! Entry: a site asks [`ProgramCodegen::shared_function`] with its key. Exit: the
//! function, emitted on the first request and only then.

use axle_codegen_llvm_kernel::ir::Function;

use super::module_cg::ModuleCg;
use super::ProgramCodegen;
use crate::error::CodegenError;

/// The functions of one family a module has built. A list searched linearly: a
/// key holds types that are only comparable, and a module has few distinct ones.
pub(crate) struct SharedFunctions<'ctx, K> {
    built: Vec<BuiltFunction<'ctx, K>>,
}

struct BuiltFunction<'ctx, K> {
    key: K,
    function: Function<'ctx>,
}

impl<K> Default for SharedFunctions<'_, K> {
    fn default() -> Self {
        Self { built: Vec::new() }
    }
}

impl<'ctx, K: PartialEq> SharedFunctions<'ctx, K> {
    /// A number no function of this family was named with yet.
    pub(crate) fn next_number(&self) -> usize {
        self.built.len() + 1
    }

    fn find(&self, key: &K) -> Option<Function<'ctx>> {
        self.built
            .iter()
            .find(|built| built.key == *key)
            .map(|built| built.function)
    }
}

/// Where a module keeps the functions of one family.
pub(crate) type FamilyOf<'ctx, K> =
    for<'m> fn(&'m mut ModuleCg<'ctx>) -> &'m mut SharedFunctions<'ctx, K>;

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// The function of `family` for `key`, built by `emit` when the module has
    /// none: under a per-function state of its own, since the asking frame's
    /// belongs to another function.
    pub(crate) fn shared_function<K: PartialEq>(
        &mut self,
        family: FamilyOf<'ctx, K>,
        key: K,
        emit: impl FnOnce(&mut Self) -> Result<Function<'ctx>, CodegenError>,
    ) -> Result<Function<'ctx>, CodegenError> {
        if let Some(function) = family(&mut self.mcg).find(&key) {
            return Ok(function);
        }
        let function = self.emit_under_fresh_state(emit)?;
        family(&mut self.mcg)
            .built
            .push(BuiltFunction { key, function });
        Ok(function)
    }
}
