//! `SemaCtx` — shared state used by the AST→HIR conversion.
//!
//! Per audit §3.3, every `pass4_typecheck::expr::*` function takes
//! `&mut SemaCtx` as its first argument. The context carries:
//!
//! - the `HirProgram` under construction (functions, types, lambdas,
//!   interned strings),
//! - the accumulated [`SemanticError`] list,
//! - monotonic id generators for [`HirNodeId`], [`LocalId`],
//!   [`ParamId`].
//!
//! More fields (scope tree, type environment, enclosing-function
//! stack, etc.) will be added as subsequent conversion themes land.

use super::scope::ScopeEnv;
use crate::SemanticError;
use axle_hir::{
    FunctionId, HirLocal, HirNodeId, HirProgram, HirType, LocalId, MethodId, ParamId, StringId,
    TypeId,
};
use std::collections::HashMap;

/// One record in a type's field layout.
#[derive(Debug, Clone)]
pub struct FieldLayoutEntry {
    pub name: String,
    pub ty: HirType,
    /// Audit AXLE_STDLIB_REFONTE.md §12.3. Captured from the AST
    /// `StructField.visibility` at registration time so
    /// `access::field_access` can enforce the `Private` /
    /// `Protected` rules.
    pub visibility: axle_ast::Visibility,
}

/// One record in a class's method table.
#[derive(Debug, Clone, Copy)]
pub struct MethodEntry {
    pub method: MethodId,
    pub function: FunctionId,
}

/// Context threaded through every AST→HIR conversion function.
pub struct SemaCtx {
    /// HIR program being built.
    pub program: HirProgram,
    /// Errors accumulated so far.
    pub errors: Vec<SemanticError>,
    /// Lexical scope for name resolution (Identifier → Local/Param).
    pub scope: ScopeEnv,
    /// Locals introduced by the function currently being converted.
    /// Drained and attached to the resulting `HirFunction` at the
    /// end of function assembly.
    pub current_locals: Vec<HirLocal>,
    /// True when the current compilation target is a stdlib
    /// `.axle` file. Audit `AXLE_STDLIB_REFONTE.md` §12.5 / §13 —
    /// stdlib sources may reference `__`-prefixed identifiers and
    /// declare free functions with prelude names; user code may
    /// not. Defaulted to `false` in `SemaCtx::new()`; the stdlib
    /// loader flips it to `true` once that path exists.
    pub is_stdlib_module: bool,
    /// Top-level type name → `TypeId`. Populated by the pre-pass
    /// in `build_hir` so declaration order no longer matters.
    pub types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`. Same pre-pass as
    /// `types_by_name`.
    pub functions_by_name: HashMap<String, FunctionId>,
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// Method table for every class TypeId. Maps method name to
    /// the pair `(MethodId, FunctionId)` — the `MethodId` is the
    /// position in the class's method list; the `FunctionId` is
    /// where the body lives on `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,

    next_hir_node_id: u32,
    next_local_id: u32,
    next_param_id: u32,
}

impl SemaCtx {
    pub fn new() -> Self {
        Self {
            program: HirProgram::new(),
            errors: Vec::new(),
            scope: ScopeEnv::new(),
            current_locals: Vec::new(),
            is_stdlib_module: false,
            types_by_name: HashMap::new(),
            functions_by_name: HashMap::new(),
            field_layouts: HashMap::new(),
            method_tables: HashMap::new(),
            next_hir_node_id: 0,
            next_local_id: 0,
            next_param_id: 0,
        }
    }

    /// Mint a fresh [`HirNodeId`]. Ids start at 0 and increase
    /// monotonically — they are opaque tokens, not indices into any
    /// vector.
    pub fn alloc_hir_node_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(self.next_hir_node_id);
        self.next_hir_node_id += 1;
        id
    }

    /// Mint a fresh [`LocalId`]. Per-function numbering is the
    /// caller's responsibility; this helper just hands out the
    /// next unused value.
    pub fn alloc_local_id(&mut self) -> LocalId {
        let id = LocalId::new(self.next_local_id);
        self.next_local_id += 1;
        id
    }

    /// Mint a fresh [`ParamId`].
    pub fn alloc_param_id(&mut self) -> ParamId {
        let id = ParamId::new(self.next_param_id);
        self.next_param_id += 1;
        id
    }

    /// Push an error onto the sink without aborting.
    pub fn err(&mut self, e: SemanticError) {
        self.errors.push(e);
    }

    /// Intern a string literal via the underlying [`HirProgram`].
    pub fn intern_string(&mut self, s: String) -> StringId {
        self.program.intern_string(s)
    }

    /// Drain the accumulated errors, leaving `self.errors` empty.
    pub fn take_errors(&mut self) -> Vec<SemanticError> {
        std::mem::take(&mut self.errors)
    }
}

impl Default for SemaCtx {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_monotonic() {
        let mut ctx = SemaCtx::new();
        assert_eq!(ctx.alloc_hir_node_id().0, 0);
        assert_eq!(ctx.alloc_hir_node_id().0, 1);
        assert_eq!(ctx.alloc_local_id().0, 0);
        assert_eq!(ctx.alloc_param_id().0, 0);
    }

    #[test]
    fn intern_string_deduplicates() {
        let mut ctx = SemaCtx::new();
        let a = ctx.intern_string("hi".into());
        let b = ctx.intern_string("hi".into());
        assert_eq!(a, b);
    }
}
