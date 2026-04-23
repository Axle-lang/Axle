//! Lexical scope for name resolution during AST→HIR conversion.
//!
//! Audit §3.3 / §5.1 — every identifier lookup must resolve to a
//! typed [`HirExprKind`] variant (`Local`, `Param`, `Call`, …). The
//! scope env is a lightweight stack of frames: `push` on block
//! entry, `pop` on exit, `declare` to add a binding, `lookup` to
//! walk frames from innermost to outermost.
//!
//! This is the MVP shape: it tracks locals and parameters only, by
//! name. Globals / functions / types will live in separate maps on
//! the `HirProgram` once P.8 lands; identifier resolution will fall
//! back to those once the local/param lookup misses.

use axle_ast::Mutability;
use axle_hir::{HirType, LocalId, ParamId};
use std::collections::HashMap;

/// What a name resolves to in the current scope.
#[derive(Debug, Clone)]
pub enum SymbolKind {
    Local(LocalId),
    Param(ParamId),
}

/// A resolved identifier: its kind, type, and mutability.
#[derive(Debug, Clone)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub ty: HirType,
    /// Whether the binding was declared `let mut` / `var` (or
    /// received a `mut<T>` parameter). `const` / plain `let`
    /// parameters produce `Const`; assignment lowering rejects
    /// writes through those.
    pub mutability: Mutability,
}

/// Stack of scope frames. Frame 0 is the function-top frame;
/// nested blocks push additional frames.
#[derive(Debug, Default)]
pub struct ScopeEnv {
    frames: Vec<HashMap<String, Symbol>>,
}

impl ScopeEnv {
    pub fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    /// Enter a new inner scope. Must be paired with a [`Self::pop`].
    pub fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    /// Leave the innermost scope. Does nothing if only the root
    /// frame remains.
    pub fn pop(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Install `name -> sym` in the innermost frame. Shadows any
    /// outer binding with the same name.
    pub fn declare(&mut self, name: String, sym: Symbol) {
        let top = self
            .frames
            .last_mut()
            .expect("ScopeEnv must always have at least one frame");
        top.insert(name, sym);
    }

    /// `true` if the innermost frame already has `name`. Used by the
    /// var-decl lowering to reject duplicate declarations in the
    /// same scope (legacy pass2_resolution / test_duplicate_variable_
    /// same_scope). Outer-scope bindings are allowed to be shadowed.
    pub fn has_in_top_frame(&self, name: &str) -> bool {
        self.frames
            .last()
            .map(|f| f.contains_key(name))
            .unwrap_or(false)
    }

    /// Walk frames innermost → outermost and return the first hit.
    pub fn lookup(&self, name: &str) -> Option<&Symbol> {
        for frame in self.frames.iter().rev() {
            if let Some(sym) = frame.get(name) {
                return Some(sym);
            }
        }
        None
    }

    /// Reset to an empty root frame. Call between function bodies.
    pub fn reset(&mut self) {
        self.frames.clear();
        self.frames.push(HashMap::new());
    }

    /// Find the type of a local variable by its [`LocalId`]. Walks
    /// every frame; returns the first hit.
    ///
    /// Used by [`crate::hir_builder::expr::assignment::lvalue_type`]
    /// (BUG-SEMA-05) so `x++` / `x += v` / `x = v` can produce a
    /// result typed from the lvalue rather than a hardcoded `I32`.
    pub fn type_of_local(&self, id: LocalId) -> Option<HirType> {
        for frame in &self.frames {
            for sym in frame.values() {
                if matches!(sym.kind, SymbolKind::Local(lid) if lid.0 == id.0) {
                    return Some(sym.ty.clone());
                }
            }
        }
        None
    }

    /// Find the type of a parameter by its [`ParamId`]. Walks every
    /// frame; returns the first hit.
    pub fn type_of_param(&self, id: ParamId) -> Option<HirType> {
        for frame in &self.frames {
            for sym in frame.values() {
                if matches!(sym.kind, SymbolKind::Param(pid) if pid.0 == id.0) {
                    return Some(sym.ty.clone());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(id: u32, ty: HirType) -> Symbol {
        Symbol {
            kind: SymbolKind::Local(LocalId::new(id)),
            ty,
            mutability: Mutability::Mutable,
        }
    }

    #[test]
    fn lookup_finds_top_frame() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        let s = env.lookup("x").expect("x should resolve");
        assert!(matches!(s.kind, SymbolKind::Local(id) if id.0 == 0));
        assert_eq!(s.ty, HirType::I32);
    }

    #[test]
    fn lookup_misses_return_none() {
        let env = ScopeEnv::new();
        assert!(env.lookup("ghost").is_none());
    }

    #[test]
    fn inner_shadows_outer() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        env.declare("x".into(), local(1, HirType::Bool));
        let inner = env.lookup("x").unwrap();
        assert_eq!(inner.ty, HirType::Bool);
        env.pop();
        let outer = env.lookup("x").unwrap();
        assert_eq!(outer.ty, HirType::I32);
    }

    #[test]
    fn pop_keeps_root_frame() {
        let mut env = ScopeEnv::new();
        env.pop();
        env.pop();
        env.declare("x".into(), local(0, HirType::I32));
        assert!(env.lookup("x").is_some());
    }

    #[test]
    fn reset_clears_everything() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        env.declare("y".into(), local(1, HirType::Bool));
        env.reset();
        assert!(env.lookup("x").is_none());
        assert!(env.lookup("y").is_none());
    }
}
