//! [`LowerCtx`] — the carrier struct threaded through every AST→HIR
//! conversion function. Owns the `HirProgram` under construction,
//! the accumulated [`SemanticError`] list, the monotonic id
//! generators, and the program-wide [`NamingCache`] /
//! per-function [`ScopeEnv`].

use super::super::scope::ScopeEnv;
use super::super::tables::NamingCache;
use crate::SemanticError;
use axle_hir::stdlib_metadata::{HirFunctionExport, InternalRole, StdlibMetadata};
use axle_hir::{HirExpr, HirExprKind, HirLocal, HirProgram, HirType, ParamId, StringId, TypeId};

/// Context threaded through every AST→HIR conversion function.
pub struct LowerCtx {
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
    /// `.axle` file. Stdlib sources may reference `__`-prefixed
    /// identifiers and declare free functions with prelude names;
    /// user code may not. Defaulted to `false` in `LowerCtx::new()`;
    /// the stdlib loader flips it to `true`.
    pub is_stdlib_module: bool,
    /// When `true`, run the flow-sensitive ownership tracker
    /// (`ownership::flow::check_function`) in addition to the
    /// counter-based [`ownership::consume`] / [`ownership::mutate`]
    /// checks. Loops walk their body to fixpoint via
    /// `walk_loop_body_fixpoint` (capped at 8 iterations per
    /// realistic lattice depth); a `debug_assert` fires if the cap
    /// is hit so cap-induced widening is visible during dev. Ships
    /// behind a CLI flag (`--check-flow-ownership`) until the rule
    /// set has matured against more user code; the runtime cost is
    /// already linear in body size with the fixpoint, so the gate
    /// is policy-driven, not performance-driven. Default `false`.
    pub check_flow_ownership: bool,
    /// `true` when the trivial-function HIR-level inliner should
    /// run after lowering. LSP / IDE callers set this to `false`
    /// so `Call` shapes survive for hover / signature-help. Default
    /// `true` (compilation paths get the perf win).
    pub inline_trivial: bool,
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

    /// `Some(class_id)` while lowering the body of a class method,
    /// else `None`. Set by `function::convert_method` around the
    /// body walk so `identifier::check` can resolve a bare name
    /// (`closed`) as an implicit `self.closed` when the
    /// current class has a field of that name.
    pub current_class: Option<TypeId>,

    /// `ParamId` of the implicit `self` parameter injected by
    /// `function::convert_method`. Used by `access::self_field_ref`
    /// so the `this` receiver is never hardcoded as `ParamId(0)`.
    pub current_self_param: Option<ParamId>,

    /// Compile-time integer-range table for the current function.
    /// Pushed on `if` / `for-of` entry, popped on exit; index-access
    /// checks consult it via `bounds::infer::infer_range`.
    pub bounds_scope: super::super::bounds::BoundsScope,

    /// Null-narrowing table for the current function. Tracks which
    /// `Local` / `Param` bindings have been proven non-null inside
    /// the current frame. Pushed/popped in lockstep with
    /// [`Self::bounds_scope`] (same `if` / loop / match-arm
    /// boundaries); consumed by `expr::access::field_access` so
    /// `if (x != null) { x.field }` works without `?.` while a bare
    /// `x.field` on a `Nullable<T>` outside a narrowed scope is
    /// rejected with E0001.
    pub null_scope: super::super::null_scope::NullScope,

    /// SIMD capability snapshot of the compilation target. Sema's
    /// `@vectorize(width: N)` validation reads this to reject
    /// requests the host can't satisfy (E0292). `None` means no
    /// capability info was supplied — fall back to the SSE2 / NEON
    /// baseline through `SimdCapabilities::baseline()`.
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,

    pub(super) next_hir_node_id: u32,
    pub(super) next_local_id: u32,
    pub(super) next_param_id: u32,
}

impl LowerCtx {
    pub fn new() -> Self {
        Self {
            program: HirProgram::new(),
            errors: Vec::new(),
            scope: ScopeEnv::new(),
            current_locals: Vec::new(),
            is_stdlib_module: false,
            check_flow_ownership: false,
            inline_trivial: true,
            naming: NamingCache::default(),
            stdlib_meta: StdlibMetadata::empty(),
            current_class: None,
            current_self_param: None,
            bounds_scope: super::super::bounds::BoundsScope::new(),
            null_scope: super::super::null_scope::NullScope::new(),
            simd_capabilities: None,
            next_hir_node_id: 0,
            next_local_id: 0,
            next_param_id: 0,
        }
    }

    /// Construct a `LowerCtx` that uses the supplied
    /// `StdlibMetadata`. Preferred over [`Self::new`] when the
    /// caller already owns a real stdlib metadata blob (e.g.
    /// deserialized from `stdlib_meta.bin`).
    pub fn with_stdlib_metadata(meta: StdlibMetadata) -> Self {
        let mut ctx = Self::new();
        ctx.stdlib_meta = meta;
        ctx
    }

    /// Return `true` if `name` is a prelude free function (sugar
    /// for `self.stdlib_meta.prelude.free_functions.contains_key(name)`).
    pub fn prelude_has(&self, name: &str) -> bool {
        self.stdlib_meta.prelude.free_functions.contains_key(name)
    }

    /// Locate the stdlib fn backing a compiler-lowered language
    /// construct (`spawn`, `await`, `__string_concat`, …). Returns
    /// `None` when the metadata has no entry (stdlib doesn't expose
    /// the role yet; codegen falls back to its inline lowering).
    pub fn lookup_internal(&self, role: InternalRole) -> Option<&HirFunctionExport> {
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
    pub fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.scope.push();
        self.bounds_scope.push();
        self.null_scope.push();
        let r = f(self);
        self.null_scope.pop();
        self.bounds_scope.pop();
        self.scope.pop();
        r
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

    /// Allocate a fresh [`HirNodeId`] and wrap `(kind, ty, span)` into
    /// a [`HirExpr`].
    pub fn make_expr(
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
    pub fn make_error(&mut self, span: axle_diagnostics::Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.alloc_hir_node_id(), span, ty)
    }

    /// Look up a type by name, emitting `E0014` on miss and returning
    /// `None`. Callers that must keep lowering despite a miss wrap
    /// the expression in `ctx.make_error(span, HirType::Error)` —
    /// never synthesise a `TypeId::new(0)` sentinel (reintroducing
    /// one re-opens the silent-aliasing bug the purge was meant to
    /// fix).
    pub fn lookup_type_or_err(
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
    pub fn walk_args_for_errors(&mut self, args: &[axle_ast::Expression]) {
        for a in args {
            let _ = super::super::expr::convert_expression(self, a);
        }
    }

    /// Look up a top-level function by bare name, emitting `E0002`
    /// (undefined variable) on miss. Callers use let-else to
    /// early-return when the name fails to resolve.
    pub fn lookup_function_or_err(
        &mut self,
        name: &str,
        span: axle_diagnostics::Span,
    ) -> Option<axle_hir::FunctionId> {
        match self.naming.ids.lookup_function(name) {
            Some(id) => Some(id),
            None => {
                self.err(SemanticError::undefined_variable(name, span));
                None
            }
        }
    }

    /// Reverse-lookup: read the declared name of a user type out of
    /// `program.types`. Thin wrapper over [`crate::pretty::type_name`]
    /// — the canonical implementation lives there.
    pub fn type_name(&self, id: TypeId) -> Option<&str> {
        crate::pretty::type_name(&self.program.types, id)
    }

    /// Render a [`TypeId`] for user-facing diagnostics. Thin wrapper
    /// over [`crate::pretty::pretty_type_id`].
    pub fn pretty_type_id(&self, id: TypeId) -> String {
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
    pub fn pretty_type(&self, ty: &axle_hir::HirType) -> String {
        crate::pretty::pretty_type(&self.program.types, ty)
    }

    /// Drain the per-function `current_locals` buffer. Called at the
    /// end of `function::convert_*` when assembling the `HirFunction`.
    pub(crate) fn take_current_locals(&mut self) -> Vec<HirLocal> {
        std::mem::take(&mut self.current_locals)
    }

    /// Walk a class's `base` chain and decide whether `sub` is the
    /// same as, or a (transitive) subclass of, `sup`. Wraps
    /// [`crate::assignability::walk_class_base`] so the late-pass
    /// `ReturnTypeChecker` can share the same implementation.
    pub fn is_subclass_or_same(&self, sub: TypeId, sup: TypeId) -> bool {
        crate::assignability::walk_class_base(&self.program.types, sub, sup)
    }

    /// Context-aware assignability check that knows about the class
    /// hierarchy — delegates to
    /// [`crate::assignability::is_assignable_with_class_base`] so the
    /// User↔User arm walks the `base` chain via
    /// [`Self::is_subclass_or_same`].
    pub fn is_assignable_in(
        &self,
        from: &axle_hir::HirType,
        to: &axle_hir::HirType,
        ctx: crate::assignability::AssignContext,
    ) -> bool {
        crate::assignability::is_assignable_with_class_base(from, to, ctx, |sub, sup| {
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
            ffi_symbol: Some("__axle_stdlib_io___string_concat".into()),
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
