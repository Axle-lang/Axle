//! Lexical scope for name resolution during AST→HIR conversion.
//!
//! Every identifier lookup must resolve to a typed [`HirExprKind`]
//! variant (`Local`, `Param`, `Call`, …). The scope env is a stack
//! of frames: `push` on block entry, `pop` on exit, `declare` to
//! add a binding, `lookup` to walk frames innermost → outermost.
//!
//! Tracks locals and parameters only, by name. Globals / functions
//! / types live in separate maps on the `HirProgram`; identifier
//! resolution falls back to those when the local/param lookup misses.

use axle_ast::Mutability;
use axle_hir::{HirType, LocalId, ParamId};
use std::collections::HashMap;

/// What a name resolves to in the current scope.
#[derive(Debug, Clone)]
pub(crate) enum SymbolKind {
    Local(LocalId),
    Param(ParamId),
}

/// A resolved identifier: its kind, type, and mutability.
#[derive(Debug, Clone)]
pub(crate) struct Symbol {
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
pub(crate) struct ScopeEnv {
    frames: Vec<HashMap<String, Symbol>>,
    /// `LocalId.0 → HirType` reverse index for O(1)
    /// [`type_of_local`](Self::type_of_local). Populated on
    /// [`declare`](Self::declare) and cleared only by
    /// [`reset`](Self::reset). Local ids are minted from a
    /// monotonic per-function counter, so shadowing a binding
    /// doesn't collide here — a "new x" gets a fresh `LocalId`.
    local_types: HashMap<u32, HirType>,
    /// `ParamId.0 → HirType` reverse index. Same design as
    /// `local_types`.
    param_types: HashMap<u32, HirType>,
    /// `LocalId.0 → Mutability` reverse index. Lets the lvalue path
    /// reject writes through a `Const` root (`my_const.field = …`,
    /// `my_const[0] = …`, `*my_const = …`) without re-walking the
    /// frame stack — the HIR Field/Index/Deref node only carries the
    /// `LocalId`, not the original name.
    local_mut: HashMap<u32, Mutability>,
    /// `ParamId.0 → Mutability`. Same design as `local_mut`.
    param_mut: HashMap<u32, Mutability>,
}

impl ScopeEnv {
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
            local_types: HashMap::new(),
            param_types: HashMap::new(),
            local_mut: HashMap::new(),
            param_mut: HashMap::new(),
        }
    }

    /// Enter a new inner scope. Must be paired with a [`Self::pop`].
    pub(crate) fn push(&mut self) {
        self.assert_invariant();
        self.frames.push(HashMap::new());
    }

    /// Leave the innermost scope. Does nothing if only the root
    /// frame remains.
    ///
    /// Does **not** purge entries from the `local_types` /
    /// `param_types` rev-indices — local ids are monotonic, so a
    /// popped frame's ids can never be re-resolved under a new
    /// binding; keeping them simplifies `type_of_local` without
    /// changing observable behaviour. The real cleanup is done by
    /// [`reset`](Self::reset) between function bodies.
    pub(crate) fn pop(&mut self) {
        self.assert_invariant();
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Install `name -> sym` in the innermost frame. Shadows any
    /// outer binding with the same name.
    pub(crate) fn declare(&mut self, name: String, sym: Symbol) {
        self.assert_invariant();
        match &sym.kind {
            SymbolKind::Local(id) => {
                self.local_types.insert(id.0, sym.ty.clone());
                self.local_mut.insert(id.0, sym.mutability.clone());
            }
            SymbolKind::Param(id) => {
                self.param_types.insert(id.0, sym.ty.clone());
                self.param_mut.insert(id.0, sym.mutability.clone());
            }
        }
        // SAFETY: `assert_invariant()` above already proves `frames` is
        // non-empty in debug builds. In release, `push`/`pop` are the only
        // mutators and both preserve the ≥1-frame invariant by construction,
        // so `last_mut()` cannot return `None` here.
        if let Some(top) = self.frames.last_mut() {
            top.insert(name, sym);
        }
    }

    /// The frame stack must always carry at least one element (the
    /// root function frame). `pop` already
    /// guards against draining below the root, but a future caller
    /// that mem::swap-d or `take()`-d the inner Vec would silently
    /// violate the invariant. The debug-assert surfaces such drift
    /// at the next `push` / `pop` / `declare` in dev / test builds.
    fn assert_invariant(&self) {
        debug_assert!(
            !self.frames.is_empty(),
            "ScopeEnv invariant violated: frame stack is empty"
        );
    }

    /// `true` if the innermost frame already has `name`. Used by the
    /// var-decl lowering to reject duplicate declarations in the
    /// same scope. Outer-scope bindings are allowed to be shadowed.
    pub(crate) fn has_in_top_frame(&self, name: &str) -> bool {
        self.frames
            .last()
            .map(|f| f.contains_key(name))
            .unwrap_or(false)
    }

    /// Walk frames innermost → outermost and return the first hit.
    pub(crate) fn lookup(&self, name: &str) -> Option<&Symbol> {
        for frame in self.frames.iter().rev() {
            if let Some(sym) = frame.get(name) {
                return Some(sym);
            }
        }
        None
    }

    /// Reset to an empty root frame. Call between function bodies.
    pub(crate) fn reset(&mut self) {
        self.frames.clear();
        self.frames.push(HashMap::new());
        self.local_types.clear();
        self.param_types.clear();
        self.local_mut.clear();
        self.param_mut.clear();
    }

    /// Find the type of a local variable by its [`LocalId`] in O(1).
    ///
    /// Used by [`crate::hir_builder::expr::assignment::lvalue_type`]
    /// so `x++` / `x += v` / `x = v` can produce a result typed from
    /// the lvalue rather than a hardcoded `I32`.
    pub(crate) fn type_of_local(&self, id: LocalId) -> Option<HirType> {
        self.local_types.get(&id.0).cloned()
    }

    /// Find the type of a parameter by its [`ParamId`] in O(1).
    pub(crate) fn type_of_param(&self, id: ParamId) -> Option<HirType> {
        self.param_types.get(&id.0).cloned()
    }

    /// Mutability of a local by its [`LocalId`] in O(1). Used by the
    /// lvalue path to flag writes through a `Const` root for
    /// projections (`my_const.field = …`, `my_const[0] = …`,
    /// `*my_const = …`). Returns `None` if the id was minted outside
    /// the current function frame (already-errored bindings,
    /// builtins).
    pub(crate) fn mutability_of_local(&self, id: LocalId) -> Option<Mutability> {
        self.local_mut.get(&id.0).cloned()
    }

    /// Mutability of a parameter by its [`ParamId`]. Same design
    /// as [`mutability_of_local`](Self::mutability_of_local).
    pub(crate) fn mutability_of_param(&self, id: ParamId) -> Option<Mutability> {
        self.param_mut.get(&id.0).cloned()
    }

    /// Reverse-lookup a local's source name by walking the frames.
    /// Linear in the number of in-scope bindings — used only on the
    /// `Const`-root diagnostic path, so the cost is irrelevant.
    pub(crate) fn find_local_name(&self, id: LocalId) -> Option<String> {
        for frame in self.frames.iter().rev() {
            for (name, sym) in frame.iter() {
                if let SymbolKind::Local(lid) = &sym.kind {
                    if lid.0 == id.0 {
                        return Some(name.clone());
                    }
                }
            }
        }
        None
    }

    /// Reverse-lookup a parameter's source name. Same design as
    /// [`find_local_name`](Self::find_local_name).
    pub(crate) fn find_param_name(&self, id: ParamId) -> Option<String> {
        for frame in self.frames.iter().rev() {
            for (name, sym) in frame.iter() {
                if let SymbolKind::Param(pid) = &sym.kind {
                    if pid.0 == id.0 {
                        return Some(name.clone());
                    }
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

    /// A fresh `ScopeEnv` and one fully reset are both
    /// invariant-clean, so `assert_invariant` does not trip on the
    /// canonical lifecycle (new → declare → push → pop → reset).
    #[test]
    fn invariant_holds_through_normal_lifecycle() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        env.declare("y".into(), local(1, HirType::Bool));
        env.pop();
        env.reset();
        // The mere fact that none of the calls panicked under
        // `cfg(debug_assertions)` proves the invariant held. Keep
        // a final operation so the env value is visibly used.
        env.declare("z".into(), local(2, HirType::I32));
        assert!(env.lookup("z").is_some());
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
