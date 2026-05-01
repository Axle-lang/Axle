//! `LowerCtx` — shared state threaded through every AST→HIR
//! conversion function as `&mut LowerCtx`. The context owns:
//!
//! - the `HirProgram` under construction (functions, types, lambdas,
//!   interned strings);
//! - the accumulated [`SemanticError`] list;
//! - monotonic id generators for [`HirNodeId`], [`LocalId`],
//!   [`ParamId`];
//! - the [`NamingCache`] (program-wide lookup tables) and the
//!   [`ScopeEnv`] (per-function scope stack).

use super::scope::ScopeEnv;
pub use super::tables::{FieldLayoutEntry, IdTable, MethodEntry, NamingCache, SignatureTable};
use crate::SemanticError;
use axle_hir::stdlib_metadata::{HirFunctionExport, InternalRole, StdlibMetadata};
use axle_hir::{
    BuiltinId, FunctionId, HirExpr, HirExprKind, HirLocal, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId, ParamId, StringId, TypeId,
};

// Audit W2.3 closed by the rename: `LowerCtx` is now the actual
// struct (formerly `SemaCtx`), no longer a `type LowerCtx = SemaCtx`
// alias. The `<'p>` lifetime split that the audit's §5.2.2 sketch
// envisages — `LowerCtx<'p>` borrowing `&'p IdTable` /
// `&'p SignatureTable` from a separate `SemaProgram` — is W2.4/W2.5
// territory; pre-existing call sites continue to take `&mut LowerCtx`
// and the borrow shape is unchanged.

/// Audit D-06: result of [`LowerCtx::resolve_callable`]. Spelt as
/// a typed enum so the call-site `match` exhaustiveness check
/// catches a regression that forgets a path (e.g. silently routing
/// an `OpaqueImport` to the same arm as `Unknown`).
#[derive(Debug, Clone, Copy)]
pub enum CallableResolution {
    /// Compiler builtin (`println`, `exit`, …).
    Builtin(BuiltinId),
    /// Top-level user function or `Class::method` mangled name.
    Function(FunctionId),
    /// `use` brought a non-stdlib symbol into scope; codegen will
    /// surface this as `HirCallTarget::Import` and the linker
    /// stitches in the real binding.
    OpaqueImport,
    /// Name doesn't resolve anywhere — caller emits E0002.
    Unknown,
}

/// Opaque snapshot of the per-function fields of [`LowerCtx`]. Captured
/// by [`LowerCtx::save_function_state`] before lowering a nested
/// declaration, restored by [`LowerCtx::restore_function_state`] once
/// the nested body has been pushed onto `program.functions`.
pub struct FunctionSnapshot {
    scope: ScopeEnv,
    current_locals: Vec<HirLocal>,
    next_local_id: u32,
    next_param_id: u32,
    current_class: Option<TypeId>,
    current_self_param: Option<ParamId>,
}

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
    /// checks. The flow tracker is a vague-4 skeleton that doesn't
    /// run a fixpoint over loops yet — it currently produces false
    /// positives on samples that conditionally consume an `own<T>`
    /// across both arms, so it ships behind a CLI flag
    /// (`--check-flow-ownership`) until the fixpoint lands. Default
    /// `false`.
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
    pub current_self_param: Option<axle_hir::ParamId>,

    /// Compile-time integer-range table for the current function
    /// (audit `axle_bounds_check_audit.md`). Pushed on `if` /
    /// `for-of` entry, popped on exit; index-access checks consult
    /// it via `bounds::infer::infer_range`.
    pub bounds_scope: super::bounds::BoundsScope,

    next_hir_node_id: u32,
    next_local_id: u32,
    next_param_id: u32,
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
            bounds_scope: super::bounds::BoundsScope::new(),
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
}

impl LowerCtx {
    /// Mint a fresh [`HirNodeId`]. Ids start at 0 and increase
    /// monotonically — they are opaque tokens, not indices into any
    /// vector.
    ///
    /// The counter lives on `LowerCtx` during lowering (this method)
    /// and is transferred to `HirProgram::next_node_id` at the end
    /// of `build_with_ctx` so Phase 2 passes (`inline_trivial`) can
    /// mint additional ids on top of the same high-water mark.
    pub fn alloc_hir_node_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(self.next_hir_node_id);
        self.next_hir_node_id += 1;
        id
    }

    /// Read-only view on the next-id counter, used by
    /// `build_with_ctx` to seed `HirProgram::next_node_id` once
    /// lowering is done.
    pub fn next_hir_node_id(&self) -> u32 {
        self.next_hir_node_id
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

    /// Reset the per-function id counters. Called by
    /// `function::convert{,_method}` at entry so every function
    /// starts from `ParamId(0)` / `LocalId(0)`. That convention is
    /// load-bearing on the codegen side: `hir_codegen::bind_parameters`
    /// indexes `cg.params` by raw `ParamId.0`, and
    /// `hir_codegen::aggregates::this_expr` hardcodes `Param(0)` as
    /// the implicit `self`.
    pub fn reset_function_ids(&mut self) {
        self.next_param_id = 0;
        self.next_local_id = 0;
    }

    /// Begin lowering a fresh function body. Consolidates the three
    /// resets every `function::convert_*` needs at the top.
    pub fn begin_function(&mut self) {
        self.scope.reset();
        self.current_locals.clear();
        self.reset_function_ids();
    }

    /// Snapshot the per-function state before lowering a **nested**
    /// function. Pairs with [`Self::restore_function_state`].
    ///
    /// After saving, the context looks like a blank slate so
    /// `function::convert` can run normally — the caller restores
    /// the parent's state once the nested body has been lowered
    /// and pushed onto `program.functions`.
    pub fn save_function_state(&mut self) -> FunctionSnapshot {
        FunctionSnapshot {
            scope: std::mem::replace(&mut self.scope, ScopeEnv::new()),
            current_locals: std::mem::take(&mut self.current_locals),
            next_local_id: std::mem::replace(&mut self.next_local_id, 0),
            next_param_id: std::mem::replace(&mut self.next_param_id, 0),
            current_class: self.current_class.take(),
            current_self_param: self.current_self_param.take(),
        }
    }

    /// Restore state captured by [`Self::save_function_state`].
    pub fn restore_function_state(&mut self, snap: FunctionSnapshot) {
        self.scope = snap.scope;
        self.current_locals = snap.current_locals;
        self.next_local_id = snap.next_local_id;
        self.next_param_id = snap.next_param_id;
        self.current_class = snap.current_class;
        self.current_self_param = snap.current_self_param;
    }
}

/// RAII guard for nested-function lowering. Snapshots the parent
/// frame's per-function state at construction (resetting the live
/// fields to a blank slate), and restores the snapshot on Drop —
/// even if the body lowering panics or returns early.
///
/// Replaces the manual `save_function_state` /
/// `restore_function_state` pair in
/// [`crate::hir_builder::stmt::lower_nested_function`]; the parent
/// frame survives the nested walk by construction.
///
/// `Deref` / `DerefMut` to `LowerCtx` so existing call sites that
/// take `&mut LowerCtx` don't need a signature change — pass
/// `&mut *guard` (or rely on auto-deref).
pub struct LowerFnCtx<'a> {
    ctx: &'a mut LowerCtx,
    snapshot: Option<FunctionSnapshot>,
}

impl<'a> LowerFnCtx<'a> {
    /// Snapshot the parent's per-function state and reset to a
    /// blank slate ready for lowering a nested fn.
    pub fn new(ctx: &'a mut LowerCtx) -> Self {
        let snapshot = Some(ctx.save_function_state());
        Self { ctx, snapshot }
    }
}

impl<'a> std::ops::Deref for LowerFnCtx<'a> {
    type Target = LowerCtx;
    fn deref(&self) -> &LowerCtx {
        self.ctx
    }
}

impl<'a> std::ops::DerefMut for LowerFnCtx<'a> {
    fn deref_mut(&mut self) -> &mut LowerCtx {
        self.ctx
    }
}

impl<'a> Drop for LowerFnCtx<'a> {
    fn drop(&mut self) {
        if let Some(snap) = self.snapshot.take() {
            self.ctx.restore_function_state(snap);
        }
    }
}

// `LowerCtx::new` impl block continued below — split here so the
// LowerFnCtx guard can sit between the `save_function_state` /
// `restore_function_state` definitions and the rest of LowerCtx's
// methods. Re-open the impl with a fresh block.
impl LowerCtx {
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

    /// Wrap a `HirStmtKind` with a span into a `HirStmt`.
    pub fn make_stmt(&self, span: axle_diagnostics::Span, kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, span)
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
            let _ = super::expr::convert_expression(self, a);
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

    /// Audit D-06: resolve a bare callable name to one of four
    /// outcomes — builtin / user fn / opaque (non-stdlib) import /
    /// unknown. Centralises the lookup-cascade that
    /// `expr/calls.rs::function_call` previously open-coded as a
    /// 4-arm nested `match`.
    ///
    /// Order:
    ///   1. Compiler builtin (`println`, `exit`, …) — they bypass
    ///      user shadowing intentionally.
    ///   2. Top-level user function (free or `Class::method`
    ///      mangled name).
    ///   3. `use` alias — recurse on the original name.
    ///   4. Otherwise: `Unknown`.
    pub fn resolve_callable(&self, name: &str) -> CallableResolution {
        if let Some(bid) = super::builtins::lookup(name) {
            return CallableResolution::Builtin(bid);
        }
        if let Some(fid) = self.naming.ids.lookup_function(name) {
            return CallableResolution::Function(fid);
        }
        if let Some(orig) = self.naming.ids.lookup_import(name) {
            if let Some(bid) = super::builtins::lookup(orig) {
                return CallableResolution::Builtin(bid);
            }
            if let Some(fid) = self.naming.ids.lookup_function(orig) {
                return CallableResolution::Function(fid);
            }
            return CallableResolution::OpaqueImport;
        }
        CallableResolution::Unknown
    }

    /// Reverse-lookup: read the declared name of a user type out of
    /// `program.types`. `None` if the id hasn't been registered yet.
    /// Used by [`LowerCtx::pretty_type`] to surface readable names in
    /// diagnostics instead of `TypeId(3)`.
    pub fn type_name(&self, id: TypeId) -> Option<&str> {
        let (_, def) = self.program.types.get(id.0 as usize)?;
        Some(match def {
            axle_hir::HirTypeDef::Struct { name, .. }
            | axle_hir::HirTypeDef::Class { name, .. }
            | axle_hir::HirTypeDef::Interface { name, .. }
            | axle_hir::HirTypeDef::Enum { name, .. }
            | axle_hir::HirTypeDef::Alias { name, .. } => name.as_str(),
        })
    }

    /// Render a [`TypeId`] for user-facing diagnostics: declared name
    /// if available, `TypeId(N)` fallback if the id hasn't been
    /// registered yet.
    pub fn pretty_type_id(&self, id: TypeId) -> String {
        self.type_name(id)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("TypeId({})", id.0))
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
