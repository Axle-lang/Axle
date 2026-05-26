//! [`LowerCtx`] — the carrier struct threaded through every AST→HIR
//! conversion function. Owns the `HirProgram` under construction,
//! the accumulated [`SemanticError`] list, the monotonic id
//! generators, and the program-wide [`NamingCache`] /
//! per-function [`ScopeEnv`].

use super::super::tables::NamingCache;
use super::function_ctx::FunctionCtx;
use crate::SemanticError;
use axle_hir::stdlib_metadata::{HirFunctionExport, InternalRole, StdlibMetadata};
use axle_hir::{HirExpr, HirExprKind, HirLocal, HirProgram, HirType, StringId, TypeId};

/// Context threaded through every AST→HIR conversion function.
///
/// **Per-program vs per-function split.** Partitions the lowering
/// state into:
///
///   * Per-program state — the `HirProgram` under construction,
///     the error sink, the naming cache, the stdlib metadata, the
///     SIMD capability snapshot, the `next_hir_node_id` counter.
///     These live directly on `LowerCtx`.
///   * Per-function state — the lexical scope, the locals buffer,
///     the current class / self / bounds / null narrowing, the
///     per-function id counters. These live on
///     [`FunctionCtx`] under the [`Self::fn_ctx`] field.
///
/// `save_function_state` / `restore_function_state` snapshot the
/// per-fn state en bloc via `mem::replace`, so any new per-fn field
/// is automatically captured.
pub(crate) struct LowerCtx {
    /// HIR program being built.
    pub program: HirProgram,
    /// Errors accumulated so far.
    pub errors: Vec<SemanticError>,
    /// True when the current compilation target is a stdlib
    /// `.axle` file. Stdlib sources may reference `__`-prefixed
    /// identifiers and declare free functions with prelude names;
    /// user code may not. Defaulted to `false` in `LowerCtx::new()`;
    /// the stdlib loader flips it to `true`.
    pub is_stdlib_module: bool,
    /// `true` when the trivial-function HIR-level inliner should
    /// run after lowering. LSP / IDE callers set this to `false`
    /// so `Call` shapes survive for hover / signature-help. Default
    /// `true` (compilation paths get the perf win).
    pub inline_trivial: bool,
    /// `true` when the post-pipeline `main_present` checker should
    /// emit `E0001` for programs lacking an entry point. CLI /
    /// codegen turn this on; LSP / partial-edit analysis flips it
    /// off so mid-edit sources don't spam diagnostics.
    pub require_main: bool,
    /// Grouped naming / layout tables — see [`NamingCache`].
    pub naming: NamingCache,
    /// Serialized stdlib shape used for (1) prelude injection
    /// (free fns like `println`, `exit` auto-visible in every
    /// user file) and (2) internal-role lookups (`spawn` →
    /// `__spawn_task` etc.).
    ///
    /// `LowerCtx::new()` leaves this empty — single source of truth
    /// is `axle_stdlib/axle/prelude.toml`, serialised into
    /// `stdlib_meta.bin` at stdlib-build time and injected through
    /// [`LowerCtx::with_stdlib_metadata`] (production path:
    /// `axle_cli::pipeline::stdlib_metadata`). Tests that need
    /// prelude behaviour inject their own metadata; no hardcoded
    /// fallback list lives in sema.
    pub stdlib_meta: StdlibMetadata,

    /// SIMD capability snapshot of the compilation target. Sema's
    /// `@vectorize(width: N)` validation reads this to reject
    /// requests the host can't satisfy (E0292). `None` means no
    /// capability info was supplied — fall back to the SSE2 / NEON
    /// baseline through `SimdCapabilities::baseline()`.
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,

    pub(super) next_hir_node_id: u32,

    /// Per-function lowering state. Reset by `begin_function`,
    /// snapshotted en bloc by `save_function_state` for nested-fn
    /// lowering.
    pub fn_ctx: FunctionCtx,

    /// Generic type-parameter scope of the enclosing class being
    /// lowered. Empty at the top level; pushed when entering a
    /// generic class's members so that `resolve_named` can map a
    /// bare `T` to `HirType::TypeParam(idx)` instead of emitting
    /// `E0014 undefined type`.
    ///
    /// Stack semantics: outer entries shadow inner ones (a method
    /// declaring its own `<U>` generic params would push on top).
    /// Use [`Self::with_type_param_scope`] to push/pop balanced.
    pub type_param_scope: Vec<String>,

    /// Cache of generic-class instantiations keyed by
    /// `(template_id, mono_dims)`. A second reference to
    /// `ArrayList<i32>` returns the same instantiation `TypeId`
    /// instead of synthesising a fresh class — keeps memory
    /// bounded and method-table lookups consistent across the
    /// whole module.
    pub generic_instances: std::collections::HashMap<(TypeId, Vec<&'static str>), TypeId>,

    /// Recursion depth of `try_instantiate`. Bumped at entry,
    /// decremented at exit; capped so a self-referential generic
    /// such as `class Bad<T> { x: Bad<Box<T>>; }` surfaces as a
    /// diagnostic instead of blowing the stack.
    pub instantiate_depth: u32,
}

impl LowerCtx {
    pub(crate) fn new() -> Self {
        Self {
            program: HirProgram::new(),
            errors: Vec::new(),
            is_stdlib_module: false,
            inline_trivial: true,
            require_main: true,
            naming: NamingCache::default(),
            stdlib_meta: StdlibMetadata::empty(),
            simd_capabilities: None,
            next_hir_node_id: 0,
            fn_ctx: FunctionCtx::fresh(),
            type_param_scope: Vec::new(),
            generic_instances: std::collections::HashMap::new(),
            instantiate_depth: 0,
        }
    }

    /// Run `f` with `params` pushed onto the type-param scope, then
    /// pop. Balanced push/pop so `f` can short-circuit without
    /// leaking the scope. Outer entries stay visible from inside.
    pub(crate) fn with_type_param_scope<R>(
        &mut self,
        params: &[String],
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let prev_len = self.type_param_scope.len();
        self.type_param_scope.extend(params.iter().cloned());
        let r = f(self);
        self.type_param_scope.truncate(prev_len);
        r
    }

    /// `Some(idx)` if `name` is in the current type-param scope —
    /// returned `idx` is the position in the scope (used to build
    /// `HirType::TypeParam(idx)`).
    pub(crate) fn lookup_type_param(&self, name: &str) -> Option<u32> {
        self.type_param_scope
            .iter()
            .position(|p| p == name)
            .map(|i| i as u32)
    }

    /// Construct a `LowerCtx` that uses the supplied
    /// `StdlibMetadata`. Preferred over [`Self::new`] when the
    /// caller already owns a real stdlib metadata blob (e.g.
    /// deserialized from `stdlib_meta.bin`).
    pub(crate) fn with_stdlib_metadata(meta: StdlibMetadata) -> Self {
        let mut ctx = Self::new();
        ctx.stdlib_meta = meta;
        ctx
    }

    /// Return `true` if `name` is a prelude free function (sugar
    /// for `self.stdlib_meta.prelude.free_functions.contains_key(name)`).
    pub(crate) fn prelude_has(&self, name: &str) -> bool {
        self.stdlib_meta.prelude.free_functions.contains_key(name)
    }

    /// Locate the stdlib fn backing a compiler-lowered language
    /// construct (`spawn`, `await`, `__string_concat`, …). Returns
    /// `None` when the metadata has no entry (stdlib doesn't expose
    /// the role yet; codegen falls back to its inline lowering).
    #[allow(dead_code)] // exercised by the unit tests below; production caller (codegen string-concat) lands later
    pub(crate) fn lookup_internal(&self, role: InternalRole) -> Option<&HirFunctionExport> {
        let qn = self.stdlib_meta.internal_functions.get(&role)?;
        self.stdlib_meta.lookup_function(&qn.module, &qn.name)
    }

    /// Run `f` between balanced `scope` + `bounds_scope` push/pop.
    /// Replaces the manual push/pop pair (scope then bounds_scope on
    /// the way in, the inverse on the way out) that was scattered
    /// across the lowering helpers (block, if_stmt, while/do_while,
    /// for_loop, for_of/for_in, try_resources, lambda, match arms,
    /// catch). Both frames pop in the right order even if `f`
    /// short-circuits; `f` returns by value here so panics are the
    /// only abrupt path.
    pub(crate) fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.fn_ctx.scope.push();
        self.fn_ctx.bounds_scope.push();
        self.fn_ctx.null_scope.push();
        let r = f(self);
        self.fn_ctx.null_scope.pop();
        self.fn_ctx.bounds_scope.pop();
        self.fn_ctx.scope.pop();
        r
    }

    /// Push an error onto the sink without aborting.
    pub(crate) fn err(&mut self, e: SemanticError) {
        self.errors.push(e);
    }

    /// Intern a string literal via the underlying [`HirProgram`].
    pub(crate) fn intern_string(&mut self, s: String) -> StringId {
        self.program.intern_string(s)
    }

    /// Drain the accumulated errors, leaving `self.errors` empty.
    pub(crate) fn take_errors(&mut self) -> Vec<SemanticError> {
        std::mem::take(&mut self.errors)
    }

    /// Allocate a fresh [`HirNodeId`] and wrap `(kind, ty, span)` into
    /// a [`HirExpr`].
    pub(crate) fn make_expr(
        &mut self,
        span: axle_diagnostics::Span,
        ty: HirType,
        kind: HirExprKind,
    ) -> HirExpr {
        HirExpr::new(self.alloc_hir_node_id(), span, ty, kind)
    }

    /// Allocate a fresh [`HirNodeId`] and produce an `HirExpr::Error`
    /// placeholder — used when an expression cannot be lowered
    /// (undefined type, missing symbol, …).
    pub(crate) fn make_error(&mut self, span: axle_diagnostics::Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.alloc_hir_node_id(), span, ty)
    }

    /// Look up a type by name, emitting `E0014` on miss and returning
    /// `None`. Callers that must keep lowering despite a miss wrap
    /// the expression in `ctx.make_error(span, HirType::Error)` —
    /// never synthesise a `TypeId::new(0)` sentinel. `TypeId(0)` is
    /// reserved for the pre-seeded primitive types in `axle_hir`, so
    /// minting it as a fallback aliases unrelated values onto the
    /// same type slot and lets the silent mismatch reach codegen.
    pub(crate) fn lookup_type_or_err(
        &mut self,
        name: &str,
        span: axle_diagnostics::Span,
    ) -> Option<TypeId> {
        match self.naming.ids.lookup_type(name) {
            Some(id) => Some(id),
            None => {
                self.err(SemanticError::undefined_type(name, span));
                None
            }
        }
    }

    /// Walk `args` purely for error collection. Used alongside
    /// `lookup_type_or_err` when the caller has already emitted its
    /// own diagnostic and wants the argument expressions type-checked
    /// so their own errors surface in the same compile pass, even
    /// though the containing expression is being discarded.
    pub(crate) fn walk_args_for_errors(&mut self, args: &[axle_ast::Expression]) {
        for a in args {
            let _ = super::super::expr::convert_expression(self, a);
        }
    }

    /// Render a [`TypeId`] for user-facing diagnostics. Thin wrapper
    /// over [`crate::pretty::pretty_type_id`].
    pub(crate) fn pretty_type_id(&self, id: TypeId) -> String {
        crate::pretty::pretty_type_id(&self.program.types, id)
    }

    /// Pretty-print a [`HirType`] for user-facing diagnostics.
    /// Recurses through pointer / collection wrappers so a
    /// `HeapOwned(User(TypeId(3)))` shows as `Point*`.
    ///
    /// Thin wrapper around [`crate::pretty::pretty_type`] — the
    /// canonical implementation lives there so late-pass checkers
    /// (`flow`, `return_type`, …) can format diagnostics without
    /// holding a `&LowerCtx`.
    pub(crate) fn pretty_type(&self, ty: &axle_hir::HirType) -> String {
        crate::pretty::pretty_type(&self.program.types, ty)
    }

    /// Drain the per-function `current_locals` buffer. Called at the
    /// end of `function::convert_*` when assembling the `HirFunction`.
    pub(crate) fn take_current_locals(&mut self) -> Vec<HirLocal> {
        std::mem::take(&mut self.fn_ctx.current_locals)
    }

    /// Walk a class's `base` chain and decide whether `sub` is the
    /// same as, or a (transitive) subclass of, `sup`. Wraps
    /// [`crate::assignability::is_subclass_of`] so the late-pass
    /// `ReturnTypeChecker` can share the same implementation.
    pub(crate) fn is_subclass_or_same(&self, sub: TypeId, sup: TypeId) -> bool {
        crate::assignability::is_subclass_of(&self.program.types, sub, sup)
    }

    /// Context-aware assignability check that knows about the class
    /// hierarchy — delegates to
    /// [`crate::assignability::is_assignable_checked`] so the
    /// User↔User arm walks the `base` chain via
    /// [`Self::is_subclass_or_same`].
    pub(crate) fn is_assignable_in(
        &self,
        from: &axle_hir::HirType,
        to: &axle_hir::HirType,
        ctx: crate::assignability::AssignContext,
    ) -> bool {
        crate::assignability::is_assignable_checked(from, to, ctx, |sub, sup| {
            self.is_subclass_or_same(sub, sup)
        })
    }
}

impl Default for LowerCtx {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_monotonic() {
        let mut ctx = LowerCtx::new();
        assert_eq!(ctx.alloc_hir_node_id().0, 0);
        assert_eq!(ctx.alloc_hir_node_id().0, 1);
        assert_eq!(ctx.alloc_local_id().0, 0);
        assert_eq!(ctx.alloc_param_id().0, 0);
    }

    #[test]
    fn intern_string_deduplicates() {
        let mut ctx = LowerCtx::new();
        let a = ctx.intern_string("hi".into());
        let b = ctx.intern_string("hi".into());
        assert_eq!(a, b);
    }

    // `LowerCtx::new()` starts with `StdlibMetadata::empty()`;
    // no hardcoded prelude fallback — callers inject the real blob
    // via `with_stdlib_metadata`.

    #[test]
    fn default_ctx_has_no_prelude_or_internals() {
        let ctx = LowerCtx::new();
        assert!(!ctx.prelude_has("println"));
        assert!(ctx.lookup_internal(InternalRole::StringConcat).is_none());
    }

    #[test]
    fn injected_metadata_drives_prelude_and_internal_lookups() {
        use axle_hir::stdlib_metadata::QualifiedName;

        let mut meta = StdlibMetadata::empty();
        meta.prelude
            .free_functions
            .insert("println".into(), QualifiedName::new("std/io", "println"));
        meta.internal_functions.insert(
            InternalRole::StringConcat,
            QualifiedName::new("std/io", "__string_concat"),
        );
        // `lookup_internal` also needs the function listed on the
        // declaring module.
        let mut io = axle_hir::stdlib_metadata::StdlibModule {
            path: "std/io".into(),
            hir: axle_hir::stdlib_metadata::HirModuleExport::default(),
        };
        io.hir.functions.push(HirFunctionExport {
            name: "__string_concat".into(),
            params: Vec::new(),
            return_type: axle_hir::stdlib_metadata::HirTypeRef::String,
            throws: Vec::new(),
            is_native: true,
            is_static: false,
            ffi_symbol: Some("__axle_stdlib_io___string_concat".into()),
            link_name: None,
            visibility: axle_hir::stdlib_metadata::Visibility::Public,
        });
        meta.modules.push(io);

        let ctx = LowerCtx::with_stdlib_metadata(meta);
        assert!(ctx.prelude_has("println"));
        let f = ctx
            .lookup_internal(InternalRole::StringConcat)
            .expect("StringConcat must resolve from injected metadata");
        assert_eq!(f.name, "__string_concat");
    }
}
