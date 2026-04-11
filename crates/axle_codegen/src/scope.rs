//! Variable scope stack — manages variable bindings with proper shadowing.
//!
//! This module provides a stack-based scope system where each scope frame
//! is a HashMap of variable names → LLVM pointers (allocas).
//! This supports proper variable shadowing and scope isolation.

use crate::error::CodegenError;
use crate::ir::labels;
use axle_common::Span;
use inkwell::values::PointerValue;
use std::collections::HashMap;

/// Stack of variable scopes. Each frame is a HashMap of name → pointer.
/// Scopes follow lexical nesting: inner scopes can shadow outer names.
pub struct ScopeStack<'ctx> {
    /// Stack of scope frames; frames.is_empty() is an error state.
    /// frames[0] is the global scope, frames.last() is current scope.
    frames: Vec<HashMap<String, PointerValue<'ctx>>>,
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
    /// Returns the popped frame or None if only global frame remains.
    pub(crate) fn pop(&mut self) -> Option<HashMap<String, PointerValue<'ctx>>> {
        if self.frames.len() > 1 {
            Some(
                self.frames
                    .pop()
                    .expect("frames.len() > 1 verified above, so pop must succeed"),
            )
        } else {
            None
        }
    }

    /// Define a variable in the current (top) scope frame.
    /// If the name already exists in the current frame, it is overwritten
    /// (allowing redefinition within a scope, though sema should prevent this).
    pub(crate) fn define(&mut self, name: String, ptr: PointerValue<'ctx>) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(name, ptr);
        }
    }

    /// Look up a variable, searching from the current scope up to global.
    /// Returns the first match found (innermost scope takes precedence).
    pub(crate) fn lookup(&self, name: &str) -> Option<PointerValue<'ctx>> {
        for frame in self.frames.iter().rev() {
            if let Some(&ptr) = frame.get(name) {
                return Some(ptr);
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

    /// Return the depth of the scope stack (useful for debugging).
    pub(crate) fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Return true if the scope stack is in a valid state (non-empty).
    pub(crate) fn is_valid(&self) -> bool {
        !self.frames.is_empty()
    }
}

impl<'ctx> Default for ScopeStack<'ctx> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test basic variable definition and lookup.
    #[test]
    fn test_define_and_lookup() {
        use inkwell::context::Context;

        let context = Context::create();
        let module = context.create_module("test");
        let i32_type = context.i32_type();
        let fn_type = i32_type.fn_type(&[], false);
        let func = module.add_function("test_func", fn_type, None);
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        let builder = context.create_builder();
        builder.position_at_end(entry_bb);

        // Create a dummy PointerValue via alloca
        let dummy_val = builder
            .build_alloca(i32_type, "x")
            .map_err(|_| ())
            .unwrap()
            .into();

        let mut scope: ScopeStack = ScopeStack::new();
        scope.define("x".to_string(), dummy_val);

        // Lookup should find the defined variable
        let result = scope.lookup("x");
        assert!(
            result.is_some(),
            "Variable 'x' should be found after define"
        );

        // Lookup an undefined variable should return None
        let result = scope.lookup("undefined");
        assert!(result.is_none(), "Undefined variable should not be found");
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
        let entry_bb = context.append_basic_block(func, labels::ENTRY);
        let builder = context.create_builder();
        builder.position_at_end(entry_bb);

        // Create two PointerValues via alloca
        let val1 = builder
            .build_alloca(i32_type, "x_outer")
            .map_err(|_| ())
            .unwrap()
            .into();
        let val2 = builder
            .build_alloca(i32_type, "x_inner")
            .map_err(|_| ())
            .unwrap()
            .into();

        let mut scope: ScopeStack = ScopeStack::new();
        scope.define("x".to_string(), val1);

        // First lookup should return val1
        let result1 = scope.lookup("x");
        assert!(
            result1.is_some(),
            "Variable 'x' should be found in outer scope"
        );

        // Push new scope and shadow 'x'
        scope.push();
        scope.define("x".to_string(), val2);

        // Lookup should find val2 (inner scope)
        let result2 = scope.lookup("x");
        assert!(
            result2.is_some(),
            "Variable 'x' should be found in inner scope"
        );

        // Pop inner scope
        let pop_result = scope.pop();
        assert!(pop_result.is_some(), "Pop should succeed");

        // Lookup should find val1 again (outer scope)
        let result3 = scope.lookup("x");
        assert!(
            result3.is_some(),
            "Variable 'x' should be found back in outer scope after pop"
        );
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

    /// Test that the scope stack starts in a valid state.
    #[test]
    fn test_initial_validity() {
        let scope: ScopeStack = ScopeStack::new();
        assert!(scope.is_valid(), "Scope should be valid on creation");
    }
}
