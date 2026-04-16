//! Variable scope stack — manages variable bindings with proper shadowing.
//!
//! Each scope frame maps `name → VariableBinding` so callers can recover
//! the Axle type of a variable directly from the scope, without having
//! to re-resolve it through `Expression.resolved_type` or the type_map.
//! This is the codegen side of BUG-S9 in the audit.
//!
//! The primary lookup API returns the full binding. A convenience
//! [`ScopeStack::lookup`] returning only the `PointerValue` is kept for
//! call sites that only need the alloca; it simply drills into the
//! binding for the pointer.

use crate::error::CodegenError;
use axle_ast::{AxleType, Mutability};
use axle_common::Span;
use inkwell::values::PointerValue;
use std::collections::HashMap;

/// Full binding information for a variable in scope.
#[derive(Clone)]
pub struct VariableBinding<'ctx> {
    /// LLVM alloca (or equivalent pointer) holding the variable's storage.
    pub alloca: PointerValue<'ctx>,
    /// Axle type of the variable — avoids a separate type lookup at every
    /// identifier-load site (BUG-S9).
    pub ty: AxleType,
    /// Mutability qualifier (Const / Mutable) — drives `=` legality.
    pub mutability: Mutability,
}

/// Stack of variable scopes. Each frame maps `name → VariableBinding`.
pub struct ScopeStack<'ctx> {
    /// Stack of scope frames; frames.is_empty() is an error state.
    /// frames[0] is the global scope, frames.last() is the current scope.
    frames: Vec<HashMap<String, VariableBinding<'ctx>>>,
}

impl<'ctx> ScopeStack<'ctx> {
    /// Create a new scope stack with a single global frame.
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    /// Push a new scope frame (e.g., on block entry or function entry).
    pub(crate) fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    /// Pop the current scope frame (e.g., on block exit).
    /// Returns the popped frame or None if only the global frame remains.
    pub(crate) fn pop(&mut self) -> Option<HashMap<String, VariableBinding<'ctx>>> {
        if self.frames.len() > 1 {
            self.frames.pop()
        } else {
            None
        }
    }

    /// Legacy helper: define a variable by pointer only.
    ///
    /// Stores an `Inferred` placeholder type and `Const` mutability. New
    /// call sites should prefer [`Self::define_binding`] so type info is
    /// visible without re-lookup.
    pub(crate) fn define(&mut self, name: String, ptr: PointerValue<'ctx>) {
        self.define_binding(
            name,
            VariableBinding {
                alloca: ptr,
                ty: AxleType::Inferred,
                mutability: Mutability::Mutable,
            },
        );
    }

    /// Define a variable with its full binding information.
    pub(crate) fn define_binding(&mut self, name: String, binding: VariableBinding<'ctx>) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(name, binding);
        }
    }

    /// Look up a variable, searching from the current scope up to global.
    /// Returns the first match found (innermost scope takes precedence).
    pub(crate) fn lookup(&self, name: &str) -> Option<PointerValue<'ctx>> {
        self.lookup_binding(name).map(|b| b.alloca)
    }

    /// Look up the full binding for a variable.
    pub(crate) fn lookup_binding(&self, name: &str) -> Option<&VariableBinding<'ctx>> {
        for frame in self.frames.iter().rev() {
            if let Some(b) = frame.get(name) {
                return Some(b);
            }
        }
        None
    }

    /// Look up a variable, returning an error if not found.
    pub(crate) fn lookup_required(
        &self,
        name: &str,
        span: Span,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        self.lookup(name)
            .ok_or_else(|| CodegenError::UndefinedVariable {
                variable_name: name.to_string(),
                span,
            })
    }

    /// Look up a full binding, returning an error if not found.
    #[allow(dead_code)]
    pub(crate) fn lookup_binding_required(
        &self,
        name: &str,
        span: Span,
    ) -> Result<&VariableBinding<'ctx>, CodegenError> {
        self.lookup_binding(name)
            .ok_or_else(|| CodegenError::UndefinedVariable {
                variable_name: name.to_string(),
                span,
            })
    }

    /// Return the depth of the scope stack (useful for debugging).
    pub(crate) fn depth(&self) -> usize {
        self.frames.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_binding<'ctx>(ptr: PointerValue<'ctx>, ty: AxleType) -> VariableBinding<'ctx> {
        VariableBinding {
            alloca: ptr,
            ty,
            mutability: Mutability::Mutable,
        }
    }

    /// Test basic variable definition and lookup.
    #[test]
    fn test_define_and_lookup() {
        use inkwell::context::Context;

        let context = Context::create();
        let module = context.create_module("test");
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        let builder = context.create_builder();
        builder.position_at_end(entry_bb);

        let dummy_val = builder
            .build_alloca(i32_type, "x")
            .map_err(|_| ())
            .unwrap();

        let mut scope: ScopeStack = ScopeStack::new();
        scope.define_binding(
            "x".to_string(),
            make_binding(dummy_val, AxleType::I32),
        );

        assert!(scope.lookup("x").is_some());
        assert!(scope.lookup("undefined").is_none());

        let b = scope.lookup_binding("x").unwrap();
        assert_eq!(b.ty, AxleType::I32);
    }

    /// Test that shadowing works correctly.
    #[test]
    fn test_shadowing() {
        use inkwell::context::Context;

        let context = Context::create();
        let module = context.create_module("test");
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = module.add_function("test_shadow_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, "entry");
        let builder = context.create_builder();
        builder.position_at_end(entry_bb);

        let val1 = builder
            .build_alloca(i32_type, "x_outer")
            .map_err(|_| ())
            .unwrap();
        let val2 = builder
            .build_alloca(i32_type, "x_inner")
            .map_err(|_| ())
            .unwrap();

        let mut scope: ScopeStack = ScopeStack::new();
        scope.define_binding("x".to_string(), make_binding(val1, AxleType::I32));
        assert!(scope.lookup("x").is_some());

        scope.push();
        scope.define_binding("x".to_string(), make_binding(val2, AxleType::I64));
        assert_eq!(scope.lookup_binding("x").unwrap().ty, AxleType::I64);

        scope.pop();
        assert_eq!(scope.lookup_binding("x").unwrap().ty, AxleType::I32);
    }

    /// Test push and pop frame management.
    #[test]
    fn test_push_pop() {
        let mut scope: ScopeStack = ScopeStack::new();
        assert_eq!(scope.depth(), 1);

        scope.push();
        assert_eq!(scope.depth(), 2);

        scope.pop();
        assert_eq!(scope.depth(), 1);

        // Can't pop below 1 frame
        assert!(scope.pop().is_none());
        assert_eq!(scope.depth(), 1);
    }

    /// Test that undefined variable lookup returns None.
    #[test]
    fn test_lookup_undefined() {
        let scope: ScopeStack = ScopeStack::new();
        assert!(scope.lookup("undefined").is_none());
    }

    /// Test that lookup_required returns an error for undefined variables.
    #[test]
    fn test_lookup_required_error() {
        let scope: ScopeStack = ScopeStack::new();
        let result = scope.lookup_required("undefined", Span::dummy());
        assert!(result.is_err());
        match result {
            Err(CodegenError::UndefinedVariable { variable_name, .. }) => {
                assert_eq!(variable_name, "undefined");
            }
            _ => panic!("Expected UndefinedVariable error"),
        }
    }

    /// Test that the scope stack starts with the initial global frame.
    #[test]
    fn test_initial_scope_depth() {
        let scope: ScopeStack = ScopeStack::new();
        assert_eq!(scope.depth(), 1, "Scope should start with 1 global frame");
    }
}
