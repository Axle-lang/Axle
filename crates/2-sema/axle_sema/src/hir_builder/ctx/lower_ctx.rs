//! [`LowerCtx`] — the carrier struct threaded through every AST→HIR
//! conversion function. Owns the `HirProgram` under construction, the
//! accumulated [`SemanticError`] list, the monotonic id generators, and the
//! program-wide [`NamingCache`].
//!
//! This file declares the state and mints HIR nodes from it. The doors onto
//! each concern — the caller's options, the per-function half, the balanced
//! scopes, the diagnostic sink, the generic caches, the synthesis guards —
//! live in the sibling modules listed in [`super`], each carrying the
//! `impl LowerCtx` block that reaches its own state.

use std::collections::HashMap;
use std::mem;
use std::sync::Arc;

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{
    CrateId, HirCallTarget, HirExpr, HirExprKind, HirLocal, HirNodeId, HirProgram, HirType,
    LocalId, NodeBuilder, NodeIdAllocator, StringId, TypeId,
};

use super::function_ctx::FunctionCtx;
use super::generics::GenericsCtx;
use super::options::LoweringOptions;
use super::synthesis_guards::SynthesisGuards;
use crate::assignability::{self, AssignContext};
use crate::hir_builder::exports::{CrateItem, ExportTable, ExportedStatic};
use crate::hir_builder::module_key::ModuleKey;
use crate::hir_builder::tables::NamingCache;
use crate::hir_builder::types::{self, UnknownExceptionPolicy};
use crate::SemanticError;

/// Context threaded through every AST→HIR conversion function.
///
/// **Four clusters, four windows.** The state is partitioned by *who writes
/// it and when*, so a reader can tell a fact that is still moving from one
/// that is settled:
///
///   * What the caller asked for — [`Self::opts`], written once when the
///     context is built and read-only for the rest of the phase.
///   * What the run has built — the `HirProgram`, the error sink, the naming
///     cache, the stdlib metadata, the `node_ids` allocator. These live
///     directly on `LowerCtx` and grow monotonically.
///   * Per-function state — the lexical scope, the locals buffer, the current
///     class / self / bounds / null narrowing, the per-function id counters.
///     These live on [`FunctionCtx`] under [`Self::fn_ctx`], and
///     `save_function_state` / `restore_function_state` snapshot them en bloc
///     via `mem::replace`, so any new per-fn field is captured automatically.
///   * Scratch state owned by one sub-phase — [`Self::generics`] for
///     monomorphisation, [`Self::synthesis_guards`] for stdlib-class re-entry.
///     Each is written by its own pass and empty-by-default everywhere else.
pub(crate) struct LowerCtx {
    /// The caller's request — see [`LoweringOptions`]. Write-once: built by
    /// `ctx_from_opts`, read everywhere.
    pub opts: LoweringOptions,
    /// HIR program being built.
    pub program: HirProgram,
    /// Errors accumulated so far.
    pub errors: Vec<SemanticError>,
    /// Grouped naming / layout tables — see [`NamingCache`].
    pub naming: NamingCache,
    /// Serialized stdlib shape used for (1) prelude injection
    /// (free fns like `println`, `exit` auto-visible in every
    /// user file) and (2) internal-role lookups
    /// (string concat → `__string_concat` etc.).
    ///
    /// `LowerCtx::new()` leaves this empty — single source of truth
    /// is `axle_stdlib/axle/prelude.toml`, serialised into
    /// `stdlib_meta.bin` at stdlib-build time and injected through
    /// [`LowerCtx::with_stdlib_metadata`] (production path:
    /// `axle_cli::pipeline::stdlib_metadata`). Tests that need
    /// prelude behaviour inject their own metadata; no hardcoded
    /// fallback list lives in sema.
    ///
    /// Shared rather than owned: the table is read-only once lowering starts,
    /// and several steps hold a copy of it across a `&mut` borrow of the
    /// context, which a copy of the whole decoded blob would pay for each time.
    pub stdlib_meta: Arc<StdlibMetadata>,

    /// The HIR node-id minter (the same `NodeIdAllocator` the post-lowering
    /// passes use, so both halves of sema share one fresh-id mechanism).
    pub(super) node_ids: NodeIdAllocator,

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

    /// Monomorphisation caches and bounds — see [`GenericsCtx`]. Written by
    /// `stdlib_class::instantiate`, empty for a program that names no generic.
    pub generics: GenericsCtx,

    /// Re-entry guards for stdlib-class synthesis — see [`SynthesisGuards`].
    /// Non-empty only while a `synthesize` call is on the stack.
    pub synthesis_guards: SynthesisGuards,

    /// The crate whose declarations are currently being lowered. Stamped
    /// onto every `HirFunction` built in this pass so the symbol-mangling
    /// step can give two crates' identically-named items distinct LLVM
    /// symbols. [`CrateId::ROOT`] on the single-crate path.
    pub current_crate: CrateId,

    /// The current crate's dependency aliases — the `use <alias>::…`
    /// names mapped to the dependency's [`CrateId`]. Consulted when a
    /// path's root segment is neither a local name nor a stdlib module
    /// alias. Empty on the single-crate path.
    pub dep_aliases: HashMap<String, CrateId>,

    /// Per-crate export index of the whole workspace — what each
    /// dependency makes visible (its `pub` items). Filled crate-by-crate
    /// before lowering; read by cross-crate resolution. Empty on the
    /// single-crate path.
    pub exports: ExportTable,

    /// The module whose declarations are being lowered — set once per
    /// top-level declaration by `declaration_visitor::walk_declarations`,
    /// which is the one seam every pass goes through.
    ///
    /// Read at an access site rather than the expression's own span: a
    /// trait's default body and a `when` method are grafted onto a class
    /// in another file, so the span names the trait's file while the
    /// module being lowered is the class's.
    pub current_module: ModuleKey,
}

impl LowerCtx {
    pub(crate) fn new() -> Self {
        Self {
            opts: LoweringOptions::default(),
            program: HirProgram::new(),
            errors: Vec::new(),
            naming: NamingCache::default(),
            stdlib_meta: Arc::new(StdlibMetadata::empty()),
            node_ids: NodeIdAllocator::new(HirNodeId::FIRST.0),
            fn_ctx: FunctionCtx::fresh(),
            type_param_scope: Vec::new(),
            generics: GenericsCtx::default(),
            synthesis_guards: SynthesisGuards::default(),
            current_crate: CrateId::ROOT,
            dep_aliases: HashMap::new(),
            exports: ExportTable::default(),
            current_module: Default::default(),
        }
    }

    /// Whether a name this compilation cannot resolve may be dropped in
    /// silence rather than reported.
    ///
    /// True only where there is provably no table to resolve against: a
    /// stdlib-mode source whose metadata names no module at all. That is the
    /// runtime's own `.axle` sources, which name types the stdlib declares
    /// while the stdlib is built on top of them — and it is the predicate
    /// rather than a proxy for one, because rejecting a name no table could
    /// hold rejects every legitimate cross-module reference.
    ///
    /// The stdlib's own build is handed the pre-discovery view of every
    /// sibling module, so its metadata is never empty and **a name that still
    /// fails there is a name that is wrong**. `is_stdlib_module` alone is the
    /// proxy: it answers "this source may name a sibling", not "this
    /// compilation is blind to its siblings", and the two differ exactly where
    /// the dispensation stops being warranted.
    ///
    /// Three readers ask it, and each pays a different price for a silent
    /// drop: an unresolved throwable becomes a type with no class id in an `!`
    /// set, which `exception_check` has nothing to compare and skips; an
    /// unresolved class base becomes a class with no parent, whose field
    /// layout is its own fields alone and whose every inherited slot index is
    /// off by the base's field count; an unresolved trait supertype becomes a
    /// trait with one fewer contract to satisfy. None of the three is
    /// recoverable later, and none is visible.
    pub(crate) fn may_drop_unresolved_name(&self) -> bool {
        self.opts.is_stdlib_module && self.stdlib_meta.modules.is_empty()
    }

    /// What an unresolved throwable name costs in this compilation.
    pub(crate) fn unknown_exception_policy(&self) -> UnknownExceptionPolicy {
        if self.may_drop_unresolved_name() {
            UnknownExceptionPolicy::Degrade
        } else {
            UnknownExceptionPolicy::Reject
        }
    }

    /// Record that `id` is declared by the module being compiled — the case
    /// where the declaring module and the compiling one are the same source.
    /// A no-op when the compilation carries no module identity, which is what
    /// leaves a user program's types on their bare names.
    pub(crate) fn stamp_type_declared_here(&mut self, id: axle_hir::TypeId) {
        if let Some(m) = self.opts.module_path.clone() {
            self.program.set_type_module(id, m);
        }
    }

    /// Begin lowering a workspace crate: stamp its [`CrateId`] (carried
    /// onto every function built until the next call) and install its
    /// dependency-alias map for cross-crate `use` / path resolution. The
    /// single-crate path never calls this, so it stays
    /// [`CrateId::ROOT`] with no dep aliases.
    pub(crate) fn enter_crate(&mut self, id: CrateId, deps: &[(String, CrateId)]) {
        self.current_crate = id;
        self.dep_aliases = deps.iter().cloned().collect();
        // The prelude and import synthesis run outside the declaration
        // walk, so a value left over from the previous crate would follow
        // them here.
        self.current_module = Default::default();
    }

    /// Resolve a bare `item` name exported by the dependency aliased
    /// `alias` in the current crate. Returns `None` when `alias` is not a
    /// declared dependency of this crate; otherwise the export-table
    /// outcome (function / type / private / missing).
    pub(crate) fn resolve_crate_item(&self, alias: &str, item: &str) -> Option<CrateItem> {
        let dep = *self.dep_aliases.get(alias)?;
        Some(self.exports.resolve(dep, item))
    }

    /// The `pub static` fields a dependency's class publishes, for a `use`
    /// that imports the class. Empty for anything that is not one.
    pub(crate) fn crate_class_statics(&self, alias: &str, class: &str) -> Vec<ExportedStatic> {
        let Some(dep) = self.dep_aliases.get(alias) else {
            return Vec::new();
        };
        self.exports.class_statics(*dep, class)
    }

    /// Run `f` with `params` pushed onto the type-param scope, then
    /// pop. Balanced for the normal (non-panicking) return path: `f`
    /// returns by value, and production code never panics (CONV-023),
    /// so the `truncate` always runs. This is not a `Drop` guard — a
    /// panic inside `f` would skip the truncate. Outer entries stay
    /// visible from inside.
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
        types::type_param_index(&self.type_param_scope, name)
    }

    /// Construct a `LowerCtx` that uses the supplied
    /// `StdlibMetadata`. Preferred over [`Self::new`] when the
    /// caller already owns a real stdlib metadata blob (e.g.
    /// deserialized from `stdlib_meta.bin`).
    pub(crate) fn with_stdlib_metadata(meta: StdlibMetadata) -> Self {
        let mut ctx = Self::new();
        ctx.stdlib_meta = Arc::new(meta);
        ctx
    }

    /// Return `true` if `name` is a prelude free function (sugar
    /// for `self.stdlib_meta.prelude.free_functions.contains_key(name)`).
    pub(crate) fn prelude_has(&self, name: &str) -> bool {
        self.stdlib_meta.prelude.free_functions.contains_key(name)
    }

    /// Intern a string literal via the underlying [`HirProgram`].
    pub(crate) fn intern_string(&mut self, s: String) -> StringId {
        self.program.intern_string(s)
    }

    /// Drain the accumulated errors, leaving `self.errors` empty.
    pub(crate) fn take_errors(&mut self) -> Vec<SemanticError> {
        mem::take(&mut self.errors)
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
    ///
    /// `ty` is the *recovery* type the placeholder advertises to the
    /// surrounding lowering, not a claim that the node holds a value. It
    /// is `HirType::Error` / `HirType::Unit` on most paths, but a recovery
    /// site deliberately passes the type the context expects (a cast's
    /// target `to`, an enum/namespace `User(id)`, `String`, `Bool`, …) so
    /// the enclosing expression type-checks against the intended shape
    /// instead of cascading a second diagnostic off an `Error` type. The
    /// node itself is `HirExprKind::Error`, so codegen never reads it as a
    /// real value regardless of the advertised type.
    pub(crate) fn make_error(&mut self, span: axle_diagnostics::Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.alloc_hir_node_id(), span, ty)
    }

    /// Mint a fresh `Call` expression — the inherent shortcut over
    /// [`NodeBuilder::build_call`] so lowering sites write `ctx.make_call(…)`
    /// without importing the trait. Absorbs the `HirCallExpr` +
    /// `effect: Default` boilerplate every call-lowering repeated; the
    /// per-site `CallEffect` is stamped later by `hir_analyses::call_effects`.
    pub(crate) fn make_call(
        &mut self,
        span: axle_diagnostics::Span,
        ty: HirType,
        target: HirCallTarget,
        args: Vec<HirExpr>,
        callee_span: axle_diagnostics::Span,
    ) -> HirExpr {
        self.build_call(span, ty, target, args, callee_span)
    }

    /// Declare a fresh function-scope local: push `HirLocal::new(id, name, ty,
    /// span)` onto the current function's `current_locals` buffer. Folds the
    /// repeated `fn_ctx.current_locals.push(HirLocal { id, name, ty, span,
    /// ..Default::default() })` boilerplate; the analysis-phase fields default
    /// until their passes stamp them. Sites needing a non-default field (e.g.
    /// `static_buf_count`) still build `HirLocal { field, ..HirLocal::new(…) }`.
    pub(crate) fn push_local(
        &mut self,
        id: LocalId,
        name: &str,
        ty: HirType,
        span: axle_diagnostics::Span,
    ) {
        self.fn_ctx
            .current_locals
            .push(HirLocal::new(id, name.to_string(), ty, span));
    }

    /// Drain the per-function `current_locals` buffer. Called at the
    /// end of `function::convert_*` when assembling the `HirFunction`.
    pub(crate) fn take_current_locals(&mut self) -> Vec<HirLocal> {
        mem::take(&mut self.fn_ctx.current_locals)
    }

    /// The *subtype* relation: `true` when `sub` is `sup`, a
    /// (transitive) subclass of a class `sup`, OR a class implementing
    /// a trait `sup`. Does **not** recognise trait →
    /// super-trait beyond identity. Wraps
    /// [`crate::assignability::is_subclass_of`] so the late-pass
    /// `ReturnTypeChecker` can share the same implementation.
    pub(crate) fn is_subclass_or_same(&self, sub: TypeId, sup: TypeId) -> bool {
        assignability::is_subclass_of(&self.program.types, sub, sup)
    }

    /// Context-aware assignability check that knows about the class
    /// hierarchy — delegates to
    /// [`crate::assignability::is_assignable_checked`] so the
    /// User↔User arm walks the `base` chain via
    /// [`Self::is_subclass_or_same`].
    pub(crate) fn is_assignable_in(
        &self,
        from: &HirType,
        to: &HirType,
        ctx: AssignContext,
    ) -> bool {
        assignability::is_assignable_checked(from, to, ctx, |sub, sup| {
            self.is_subclass_or_same(sub, sup)
        })
    }
}

impl NodeBuilder for LowerCtx {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        &mut self.node_ids
    }
}

impl Default for LowerCtx {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::StdlibModule;

    use super::*;

    #[test]
    fn ids_are_monotonic() {
        let mut ctx = LowerCtx::new();
        // Node ids start above `HirNodeId::SYNTHETIC`, which is reserved for
        // nodes built outside lowering; local and param ids have no such
        // sentinel and start at zero.
        assert_eq!(ctx.alloc_hir_node_id(), HirNodeId::FIRST);
        assert_eq!(ctx.alloc_hir_node_id().0, HirNodeId::FIRST.0 + 1);
        assert_eq!(ctx.alloc_local_id().0, 0);
        assert_eq!(ctx.alloc_param_id().0, 0);
    }

    /// The dispensation is bounded by what is *knowable*, not by who is
    /// compiling. A stdlib source analysed with no sibling view has no table
    /// to ask, so an unresolved name is dropped; the stdlib's own build is
    /// handed the pre-discovery view of every sibling, and a name that still
    /// fails there is a name that is wrong.
    ///
    /// This is the probe that used to build green: adding
    /// `class P : NoSuchBaseAnywhere` to a stdlib module produced a class with
    /// no parent, whose every inherited slot index was off by the base's field
    /// count, and nothing was reported. `is_stdlib_module` alone answers "this
    /// source may name a sibling" — not "this compilation is blind to its
    /// siblings", which is the question the silence needs answered yes.
    #[test]
    fn test_may_drop_unresolved_name_only_without_a_sibling_view() {
        let mut ctx = LowerCtx::new();
        assert!(
            !ctx.may_drop_unresolved_name(),
            "a user program resolves against the full stdlib metadata"
        );

        ctx.opts.is_stdlib_module = true;
        assert!(
            ctx.may_drop_unresolved_name(),
            "a stdlib source with no module view has no table to ask"
        );

        Arc::make_mut(&mut ctx.stdlib_meta)
            .modules
            .push(StdlibModule {
                path: "std/lang".into(),
                hir: Default::default(),
            });
        assert!(
            !ctx.may_drop_unresolved_name(),
            "with the sibling view in hand, an unresolved name is wrong"
        );
    }

    /// The exception policy is the same question with a different price, so it
    /// must move with the predicate rather than carry its own copy.
    #[test]
    fn test_unknown_exception_policy_follows_the_same_predicate() {
        let mut ctx = LowerCtx::new();
        ctx.opts.is_stdlib_module = true;
        assert!(matches!(
            ctx.unknown_exception_policy(),
            UnknownExceptionPolicy::Degrade
        ));
        Arc::make_mut(&mut ctx.stdlib_meta)
            .modules
            .push(StdlibModule {
                path: "std/lang".into(),
                hir: Default::default(),
            });
        assert!(matches!(
            ctx.unknown_exception_policy(),
            UnknownExceptionPolicy::Reject
        ));
    }

    #[test]
    fn intern_string_deduplicates() {
        let mut ctx = LowerCtx::new();
        let a = ctx.intern_string("hi".into());
        let b = ctx.intern_string("hi".into());
        assert_eq!(a, b);
    }

    /// `begin_function` must clear `unsafe_depth` so an unbalanced
    /// `unsafe` region in one function can never leak the raw-pointer
    /// gate into the next. With `begin_function` resetting via
    /// `FunctionCtx::fresh`, the depth is 0 even after a deliberately
    /// unbalanced bump.
    #[test]
    fn test_begin_function_clears_unsafe_depth_between_functions() {
        let mut ctx = LowerCtx::new();
        // Simulate an unbalanced `unsafe` bump in "function N".
        ctx.fn_ctx.unsafe_depth = 3;
        assert!(ctx.in_unsafe());
        // Entering "function N+1" must wipe it.
        ctx.begin_function();
        assert!(
            !ctx.in_unsafe(),
            "unsafe_depth must not leak from one function into the next"
        );
    }

    /// `begin_function` resets every per-function narrowing scope to a
    /// single root frame, so pushed-but-not-popped frames from one
    /// function don't bleed into the next.
    #[test]
    fn test_begin_function_resets_per_fn_scopes_to_root() {
        let mut ctx = LowerCtx::new();
        // Push frames without popping (simulating an aborted lowering).
        ctx.fn_ctx.bounds_scope.push();
        ctx.fn_ctx.null_scope.push();
        ctx.fn_ctx.type_scope.push();
        assert!(ctx.fn_ctx.bounds_scope.frame_count() > 1);

        ctx.begin_function();
        assert_eq!(
            ctx.fn_ctx.bounds_scope.frame_count(),
            1,
            "bounds_scope must reset to one root frame"
        );
        assert_eq!(ctx.fn_ctx.null_scope.frame_count(), 1);
        assert_eq!(ctx.fn_ctx.type_scope.frame_count(), 1);
    }

    // `LowerCtx::new()` starts with `StdlibMetadata::empty()`;
    // no hardcoded prelude fallback — callers inject the real blob
    // via `with_stdlib_metadata`.

    #[test]
    fn default_ctx_has_no_prelude() {
        let ctx = LowerCtx::new();
        assert!(!ctx.prelude_has("println"));
    }

    #[test]
    fn injected_metadata_drives_prelude_lookup() {
        use axle_hir::stdlib_metadata::QualifiedName;

        let mut meta = StdlibMetadata::empty();
        meta.prelude
            .free_functions
            .insert("println".into(), QualifiedName::new("std/io", "println"));

        let ctx = LowerCtx::with_stdlib_metadata(meta);
        assert!(ctx.prelude_has("println"));
    }
}
