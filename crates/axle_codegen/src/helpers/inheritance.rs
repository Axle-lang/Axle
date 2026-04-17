//! Walk an Axle class's inheritance chain to resolve a method's LLVM
//! function value.
//!
//! Mirrors the sema-side lookup in
//! `axle_sema::analyzer::pass2_resolution::expr_method_call::lookup_method_symbol`
//! so both sides agree on dispatch without a vtable.

use crate::codegen::Codegen;
use inkwell::values::FunctionValue;

impl<'ctx> Codegen<'ctx> {
    /// Resolve `struct_name::method_name` by walking up the inheritance
    /// chain.
    ///
    /// Starts at `struct_name` and, for each class in the chain, looks
    /// for `ClassName_method_name` in the codegen's `functions` map.
    /// Returns the first hit — or `None` if the method is undefined
    /// anywhere in the chain.
    pub(crate) fn resolve_inherited_method(
        &self,
        struct_name: &str,
        method_name: &str,
    ) -> Option<FunctionValue<'ctx>> {
        let mut current = Some(struct_name.to_string());
        while let Some(name) = current {
            let candidate = format!("{}_{}", name, method_name);
            if let Some(f) = self.functions.get(&candidate).copied() {
                return Some(f);
            }
            current = self.type_mapper.get_class_parent(&name);
        }
        None
    }
}
