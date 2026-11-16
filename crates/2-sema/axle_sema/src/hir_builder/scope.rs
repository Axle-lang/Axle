//! Lexical scope for name resolution during AST→HIR conversion.
//!
//! Every identifier lookup must resolve to a typed `HirExprKind`
//! variant (`Local`, `Param`, `Call`, …).
//!
//! The name→symbol frame stack is the kernel's [`ScopeStack`]: `push` on block
//! entry, `pop` on exit, `declare` to add a binding, `lookup` to walk frames
//! innermost → outermost. The kernel owns the mechanism — the frame stack, the
//! shadowing search, the root frame that a stray `pop` can never drain.
//!
//! On top of that stack this type keeps four id-keyed reverse indices
//! (`local_types` / `param_types` / `local_mut` / `param_mut`): the HIR
//! `Local` / `Param` / `Field` / `Index` / `Deref` nodes carry only a
//! [`LocalId`] / [`ParamId`], so the lvalue and result-typing paths
//! recover the binding's type and mutability from the id without a name.
//!
//! Tracks locals and parameters only, by name. Globals / functions /
//! types live in separate maps on the `HirProgram`; identifier
//! resolution falls back to those when the local/param lookup misses.

use std::collections::HashMap;

use axle_ast::Mutability;
use axle_hir::{HirType, LocalId, ParamId};

use axle_sema_kernel::scope::ScopeStack;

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

/// Name resolution scope for one function body.
///
/// `names` is the kernel frame stack (frame 0 is the function-top frame;
/// nested blocks push additional frames). The four id-keyed maps are the
/// reverse indices the projection lvalue path reads from a bare id.
#[derive(Debug, Default)]
pub(crate) struct ScopeEnv {
    /// Name → symbol, as a lexically-scoped shadowing frame stack. Push,
    /// pop, innermost-first lookup and the never-popped root frame are
    /// the kernel [`ScopeStack`]'s contract.
    names: ScopeStack<String, Symbol>,
    /// `LocalId.0 → HirType` reverse index for O(1)
    /// [`type_of_local`](Self::type_of_local). Populated on
    /// [`declare`](Self::declare); never purged within a function — a fresh
    /// `ScopeEnv` is built per function body (the `FunctionCtx` is replaced en
    /// bloc by `begin_function`), so no in-place clear is needed. Local ids are
    /// minted from a monotonic per-function counter, so shadowing a binding
    /// doesn't collide here — a "new x" gets a fresh [`LocalId`].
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
            names: ScopeStack::new(),
            local_types: HashMap::new(),
            param_types: HashMap::new(),
            local_mut: HashMap::new(),
            param_mut: HashMap::new(),
        }
    }

    /// Enter a new inner scope. Must be paired with a [`Self::pop`].
    pub(crate) fn push(&mut self) {
        self.names.push();
    }

    /// Leave the innermost scope. Does nothing if only the root frame
    /// remains — the kernel stack never pops its root.
    ///
    /// Does **not** purge entries from the `local_types` / `param_types`
    /// / `local_mut` / `param_mut` rev-indices — local ids are
    /// monotonic, so a popped frame's ids can never be re-resolved under
    /// a new binding; keeping them simplifies the id-keyed accessors
    /// without changing observable behaviour. The whole [`ScopeEnv`] is
    /// rebuilt per function body (`FunctionCtx::fresh`), so no
    /// cross-function purge is needed here.
    pub(crate) fn pop(&mut self) {
        self.names.pop();
    }

    /// Install `name -> sym` in the innermost frame. Shadows any
    /// outer binding with the same name.
    pub(crate) fn declare(&mut self, name: String, sym: Symbol) {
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
        self.names.insert(name, sym);
    }

    /// `true` if the innermost frame already has `name`. Used by the
    /// var-decl lowering to reject duplicate declarations in the
    /// same scope. Outer-scope bindings are allowed to be shadowed,
    /// so this asks the top frame alone, not the whole stack.
    pub(crate) fn has_in_top_frame(&self, name: &str) -> bool {
        self.names.top_contains(name)
    }

    /// Walk frames innermost → outermost and return the first hit.
    pub(crate) fn lookup(&self, name: &str) -> Option<&Symbol> {
        self.names.get(name)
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

    /// Reverse-lookup a local's source name by walking the in-scope
    /// bindings innermost → outermost. Linear in the number of live
    /// bindings — used only on the `Const`-root diagnostic path, so the
    /// cost is irrelevant.
    ///
    /// Local ids are unique per function, so the first (and only) match is
    /// the live binding.
    pub(crate) fn find_local_name(&self, id: LocalId) -> Option<String> {
        self.names.iter().find_map(|(name, sym)| match &sym.kind {
            SymbolKind::Local(lid) if lid.0 == id.0 => Some(name.clone()),
            SymbolKind::Local(_) | SymbolKind::Param(_) => None,
        })
    }

    /// Reverse-lookup a parameter's source name. Same design as
    /// [`find_local_name`](Self::find_local_name).
    pub(crate) fn find_param_name(&self, id: ParamId) -> Option<String> {
        self.names.iter().find_map(|(name, sym)| match &sym.kind {
            SymbolKind::Param(pid) if pid.0 == id.0 => Some(name.clone()),
            SymbolKind::Param(_) | SymbolKind::Local(_) => None,
        })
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

    fn param(id: u32, ty: HirType, mutability: Mutability) -> Symbol {
        Symbol {
            kind: SymbolKind::Param(ParamId::new(id)),
            ty,
            mutability,
        }
    }

    // A block's bindings end at its closing brace: the name is unknown after it.
    #[test]
    fn test_binding_declared_in_a_block_is_unknown_after_the_block_e0002() {
        let (_program, errors) = crate::tests::analyze_code_recovering(
            "fn main() : i32 { { let y : i32 = 2; } return y; }",
        );
        assert!(
            errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0002),
            "{errors:?}"
        );
    }

    // The outer binding is restored when the inner block closes, so its value is still in scope.
    #[test]
    fn test_outer_binding_is_readable_after_an_inner_shadow_closes_silently() {
        let (_program, errors) = crate::tests::analyze_code_recovering(
            "fn main() : i32 { let x : i32 = 1; { let x : i32 = 2; } return x; }",
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_same_frame_redeclaration_of_a_local_is_e0003() {
        let (_program, errors) = crate::tests::analyze_code_recovering(
            "fn main() : void { let x : i32 = 1; let x : i32 = 2; }",
        );
        let duplicates = errors
            .iter()
            .filter(|e| e.code == crate::error::ErrorCode::E0003)
            .count();
        assert_eq!(duplicates, 1, "{errors:?}");
    }

    #[test]
    fn test_repeated_parameter_name_is_e0003() {
        let (_program, errors) = crate::tests::analyze_code_recovering(
            "fn dup(x : i32, x : i32) : i32 { return x; } fn main() : void { }",
        );
        assert!(
            errors
                .iter()
                .any(|e| e.code == crate::error::ErrorCode::E0003),
            "{errors:?}"
        );
    }

    // A tuple destructuring is a binding like any other, so it may shadow in a nested block.
    #[test]
    fn test_tuple_destructuring_shadows_an_outer_name_in_a_block_silently() {
        let (_program, errors) = crate::tests::analyze_code_recovering(
            "fn main() : i32 { let q : i32 = 1; { let (q, r) = (2, 3); } return q; }",
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    // A top-level function outranks the prelude builtin of the same name, so the
    // user body is the one the call reaches.
    #[test]
    fn test_user_function_named_like_a_prelude_builtin_is_kept_as_a_user_function() {
        let (program, errors) = crate::tests::analyze_code_recovering(
            "fn println(x : i32) : i32 { return x * 2; } fn main() : i32 { return println(21); }",
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(
            program.iter_user_functions().any(|f| f.name == "println"),
            "the user `println` must survive lowering"
        );
    }

    #[test]
    fn test_lookup_top_frame_binding_resolves() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        let s = env.lookup("x").expect("x should resolve");
        assert!(matches!(s.kind, SymbolKind::Local(id) if id.0 == 0));
        assert_eq!(s.ty, HirType::I32);
    }

    #[test]
    fn test_lookup_absent_name_returns_none() {
        let env = ScopeEnv::new();
        assert!(env.lookup("ghost").is_none());
    }

    #[test]
    fn test_lookup_inner_binding_shadows_outer() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        env.declare("x".into(), local(1, HirType::Bool));
        let inner = env.lookup("x").expect("inner x resolves");
        assert_eq!(inner.ty, HirType::Bool);
        env.pop();
        let outer = env.lookup("x").expect("outer x resolves");
        assert_eq!(outer.ty, HirType::I32);
    }

    #[test]
    fn test_pop_below_root_keeps_root_frame() {
        let mut env = ScopeEnv::new();
        env.pop();
        env.pop();
        env.declare("x".into(), local(0, HirType::I32));
        assert!(env.lookup("x").is_some());
    }

    #[test]
    fn test_declare_through_lifecycle_resolves_last_binding() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        env.declare("y".into(), local(1, HirType::Bool));
        env.pop();
        env.declare("z".into(), local(2, HirType::I32));
        assert!(env.lookup("z").is_some());
        // The popped inner binding is gone; the outer ones remain.
        assert!(env.lookup("y").is_none());
        assert!(env.lookup("x").is_some());
    }

    #[test]
    fn test_type_of_local_declared_returns_type() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::Bool));
        assert_eq!(env.type_of_local(LocalId::new(0)), Some(HirType::Bool));
    }

    #[test]
    fn test_type_of_local_unknown_id_returns_none() {
        let env = ScopeEnv::new();
        assert_eq!(env.type_of_local(LocalId::new(9)), None);
    }

    #[test]
    fn test_mutability_of_local_declared_returns_mutability() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        assert_eq!(
            env.mutability_of_local(LocalId::new(0)),
            Some(Mutability::Mutable)
        );
    }

    #[test]
    fn test_mutability_of_local_unknown_id_returns_none() {
        let env = ScopeEnv::new();
        assert_eq!(env.mutability_of_local(LocalId::new(9)), None);
    }

    #[test]
    fn test_find_local_name_declared_returns_name() {
        let mut env = ScopeEnv::new();
        env.declare("counter".into(), local(3, HirType::I32));
        assert_eq!(
            env.find_local_name(LocalId::new(3)),
            Some("counter".to_string())
        );
    }

    #[test]
    fn test_find_local_name_unknown_id_returns_none() {
        let mut env = ScopeEnv::new();
        // A param binding must not answer a local reverse-lookup.
        env.declare("p".into(), param(0, HirType::I32, Mutability::Immutable));
        assert_eq!(env.find_local_name(LocalId::new(0)), None);
    }

    #[test]
    fn test_has_in_top_frame_present_name_returns_true() {
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        assert!(env.has_in_top_frame("x"));
        assert!(!env.has_in_top_frame("y"));
    }

    #[test]
    fn test_has_in_top_frame_outer_binding_returns_false() {
        // A name bound in an outer frame is shadowable, so the inner
        // frame does not report it as its own — that is what lets a
        // nested block redeclare a name the enclosing block owns.
        let mut env = ScopeEnv::new();
        env.declare("x".into(), local(0, HirType::I32));
        env.push();
        assert!(!env.has_in_top_frame("x"));
        assert!(env.lookup("x").is_some());
    }
}
