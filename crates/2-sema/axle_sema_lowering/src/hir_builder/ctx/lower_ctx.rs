//! [`LowerCtx`] — the carrier struct threaded through every AST→HIR
//! conversion function. Owns the `HirProgram` under construction, the
//! accumulated [`SemanticError`] list, the monotonic id generators, and the
//! program-wide [`NamingCache`].
//!
//! This file declares the state and mints HIR nodes from it. The doors onto
//! each concern — the caller's options, the crate being lowered, the
//! per-function half, the balanced scopes, the diagnostic sink, the generic
//! caches, the synthesis guards — live in the sibling modules listed in
//! [`super`], each carrying the `impl LowerCtx` block that reaches its own
//! state.

use std::collections::HashSet;
use std::mem;
use std::sync::Arc;

use axle_hir_core::ids::{HirNodeId, LocalId, StringId, TypeId};
use axle_hir_core::positions::TypeParamIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::CallReturn;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirLocal, HirProgram, NodeIdAllocator};
use axle_hir_exports::StdlibMetadata;

use super::crate_ctx::CrateCtx;
use super::function_ctx::FunctionCtx;
use super::generics::GenericsCtx;
use super::options::LoweringOptions;
use super::synthesis_guards::SynthesisGuards;
use crate::assignability::{self, AssignContext};
use crate::hir_builder::expr::mem::value_gestures::ValueGestureFns;
use crate::hir_builder::module_key::ModuleKey;
use crate::hir_builder::tables::NamingCache;
use crate::hir_builder::types::{self, UnknownExceptionPolicy};
use crate::SemanticError;

/// Context threaded through every AST→HIR conversion function.
///
/// **Five clusters, five windows.** The state is partitioned by *who writes
/// it and when*, so a reader can tell a fact that is still moving from one
/// that is settled:
///
///   * What the caller asked for — [`Self::opts`], written once when the
///     context is built and read-only for the rest of the phase.
///   * What the run has built — the [`HirProgram`], the error sink, the naming
///     cache, the stdlib metadata, the `node_ids` allocator. These live
///     directly on `LowerCtx` and grow monotonically.
///   * The crate being lowered and its dependency-resolution tables —
///     `current_crate`, `dep_aliases` and `exports`, grouped in
///     [`Self::crate_ctx`] and installed per crate by [`LowerCtx::enter_crate`]. The
///     per-declaration `current_module` stays here, on the carrier.
///   * Per-function state — the lexical scope, the locals buffer, the current
///     class / self / bounds / null narrowing, the per-function id counters.
///     These live on [`FunctionCtx`] under [`Self::fn_ctx`], and
///     [`LowerCtx::save_function_state`] / [`LowerCtx::restore_function_state`]
///     snapshot them en bloc via `mem::replace`, so any new per-fn field is
///     captured automatically.
///   * Scratch state owned by one sub-phase — [`Self::generics`] for
///     monomorphisation, [`Self::synthesis_guards`] for stdlib-class re-entry.
///     Each is written by its own pass and empty-by-default everywhere else.
pub(crate) struct LowerCtx {
    /// The caller's request — see [`LoweringOptions`]. Write-once: set when
    /// the run is built, read everywhere.
    pub opts: LoweringOptions,
    /// HIR program being built.
    pub program: HirProgram,
    /// Errors accumulated so far.
    pub errors: Vec<SemanticError>,
    /// Grouped naming / layout tables — see [`NamingCache`].
    pub naming: NamingCache,
    /// Every type name the program declares at top level, collected from the
    /// ASTs before the prelude is materialised — the prelude's exclusion list.
    /// Written by [`LowerCtx::set_declared_types`] and read by
    /// [`LowerCtx::owns_prelude_type`], both in [`super::type_declarations`],
    /// which is where the rule lives.
    pub(super) declared_types: HashSet<String>,
    /// Serialized stdlib shape used for (1) prelude injection
    /// (free fns like `println`, `exit` auto-visible in every
    /// user file) and (2) internal-role lookups
    /// (string concat → `__string_concat` etc.).
    ///
    /// [`LowerCtx::new()`] leaves this empty — single source of truth is
    /// `axle_stdlib/axle/prelude.toml`, serialised into `stdlib_meta.bin` at
    /// stdlib-build time and injected through
    /// [`LowerCtx::with_stdlib_metadata`] (production path:
    /// `axle_cli::pipeline::stdlib_metadata`). Tests that need prelude
    /// behaviour inject their own metadata; no hardcoded fallback list lives in
    /// sema.
    ///
    /// Shared rather than owned: the table is read-only once lowering starts,
    /// and several steps hold a copy of it across a `&mut` borrow of the
    /// context, which a copy of the whole decoded blob would pay for each time.
    pub stdlib_meta: Arc<StdlibMetadata>,

    /// The HIR node-id minter (the same [`NodeIdAllocator`] the post-lowering
    /// passes use, so both halves of sema share one fresh-id mechanism).
    pub(super) node_ids: NodeIdAllocator,

    /// Per-function lowering state. Reset by [`LowerCtx::begin_function`],
    /// snapshotted en bloc by [`LowerCtx::save_function_state`] for nested-fn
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

    /// The crate being lowered and the tables its cross-crate resolution
    /// reads — see [`CrateCtx`]. Installed per crate by `enter_crate`; empty
    /// and at the root crate on the single-crate path.
    pub crate_ctx: CrateCtx,

    /// The module whose declarations are being lowered — set once per
    /// top-level declaration by `declaration_visitor::walk_declarations`,
    /// which is the one seam every pass goes through.
    ///
    /// Read at an access site rather than the expression's own span: a
    /// trait's default body and a `when` method are grafted onto a class
    /// in another file, so the span names the trait's file while the
    /// module being lowered is the class's.
    pub current_module: ModuleKey,

    /// The copy and transfer functions synthesised for the structs a `copy`
    /// or an `own` named, and the copies whose body is still owed.
    pub(crate) value_gestures: ValueGestureFns,

    /// The span of the expression an `await` is currently lowering as its
    /// operand. A `.timeout(ms)` call bounds a wait only when it is that
    /// operand, so the method arm compares its own span against this one.
    /// Written by `await_expr` around the lowering of its operand, `None`
    /// everywhere else.
    pub(in crate::hir_builder) awaited_operand: Option<axle_diagnostics::Span>,
}

impl LowerCtx {
    pub(crate) fn new() -> Self {
        Self {
            opts: LoweringOptions::default(),
            program: HirProgram::new(),
            errors: Vec::new(),
            naming: NamingCache::default(),
            declared_types: HashSet::new(),
            stdlib_meta: Arc::new(StdlibMetadata::empty()),
            node_ids: NodeIdAllocator::new(u32::from(HirNodeId::FIRST)),
            fn_ctx: FunctionCtx::fresh(),
            type_param_scope: Vec::new(),
            generics: GenericsCtx::default(),
            synthesis_guards: SynthesisGuards::default(),
            crate_ctx: CrateCtx::default(),
            current_module: Default::default(),
            value_gestures: ValueGestureFns::default(),
            awaited_operand: None,
        }
    }

    /// The id of a type already synthesised for `name` anywhere in this program,
    /// re-registered in the current crate's name table.
    ///
    /// A synthesised type lives in `program.types`, which survives the per-crate
    /// name-table reset. Without this door a later crate mints a second id for
    /// one name, and the two layouts then fail to agree. The name table is the
    /// fast path; this is the one that answers across crates.
    pub(in crate::hir_builder) fn synthesized_type(&mut self, name: &str) -> Option<TypeId> {
        let id = self
            .program
            .types
            .iter()
            .find_map(|(id, def)| (def.name() == name).then_some(*id))?;
        self.naming.ids.insert_type(name.to_string(), id);
        Some(id)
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
    pub(crate) fn stamp_type_declared_here(&mut self, id: axle_hir_core::ids::TypeId) {
        if let Some(m) = self.opts.module_path.clone() {
            self.program.set_type_module(id, m);
        }
    }

    /// Run `f` with `params` pushed onto the type-param scope, then
    /// pop. Balanced for the normal (non-panicking) return path: `f`
    /// returns by value, and production code never panics (CONV-023),
    /// so the `truncate` always runs.
    ///
    /// This is not a `Drop` guard — a panic inside `f` would skip the truncate.
    /// Outer entries stay visible from inside.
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
    pub(crate) fn lookup_type_param(&self, name: &str) -> Option<TypeParamIndex> {
        types::type_param_index(&self.type_param_scope, name)
    }

    /// Construct a [`LowerCtx`] that uses the supplied [`StdlibMetadata`].
    /// Preferred over [`Self::new`] when the caller already owns a real stdlib
    /// metadata blob (e.g. deserialized from `stdlib_meta.bin`).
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
    /// is [`HirType::Error`] / [`HirType::Unit`] on most paths, but a recovery
    /// site deliberately passes the type the context expects (a cast's
    /// target `to`, an enum/namespace `User(id)`, `String`, `Bool`, …) so
    /// the enclosing expression type-checks against the intended shape
    /// instead of cascading a second diagnostic off an `Error` type.
    ///
    /// The node itself is [`HirExprKind::Error`], so codegen never reads it as
    /// a real value regardless of the advertised type.
    pub(crate) fn make_error(&mut self, span: axle_diagnostics::Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.alloc_hir_node_id(), span, ty)
    }

    /// Mint a fresh `Call` expression — the inherent shortcut over
    /// [`NodeBuilder::build_call`] so lowering sites write `ctx.make_call(…)`
    /// without importing the trait. Absorbs the `HirCallExpr` +
    /// `effect: Default` boilerplate every call-lowering repeated; the
    /// per-site `CallEffect` is stamped later by `hir_analyses::call_effects`,
    /// except [`CallReturn`], which is written here: the flow facts that read
    /// it (narrowing after a guard clause, definite assignment) run while the
    /// body is still being lowered, and the callee's catalogue row is known now.
    pub(crate) fn make_call(
        &mut self,
        span: axle_diagnostics::Span,
        ty: HirType,
        target: HirCallTarget,
        args: Vec<HirExpr>,
        callee_span: axle_diagnostics::Span,
    ) -> HirExpr {
        let returns = self.callee_return(&target);
        let mut call = self.build_call(span, ty, target, args, callee_span);
        if let HirExprKind::Call(payload) = &mut call.kind {
            payload.effect.set_returns(returns);
        }
        call
    }

    /// Whether control comes back from a call to `target`, as its callee's
    /// declaration answers ([`HirFunction::never_returns`]).
    ///
    /// Only a direct function target can be answered: an indirect call, a method
    /// on a trait object or a builtin names no body-less runtime binding. The
    /// callee's slot is reserved with the facts that answer before any body is
    /// lowered, so the verdict does not depend on declaration order.
    fn callee_return(&self, target: &HirCallTarget) -> CallReturn {
        let HirCallTarget::Function(callee) = target else {
            return CallReturn::Returns;
        };
        let never_returns = self
            .program
            .try_function(*callee)
            .is_some_and(HirFunction::never_returns);
        if never_returns {
            CallReturn::NeverReturns
        } else {
            CallReturn::Returns
        }
    }

    /// Declare a fresh function-scope local: push `HirLocal::new(id, name, ty,
    /// span)` onto the current function's `current_locals` buffer. Folds the
    /// repeated `fn_ctx.current_locals.push(HirLocal { id, name, ty, span,
    /// ..Default::default() })` boilerplate; the analysis-phase fields default
    /// until their passes stamp them. A site needing a non-default stamp (e.g.
    /// `static_buf_count`) builds the local itself and writes it through the
    /// stamp's `set_…` door.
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

    /// Refuse a local the author names like one of the function's parameters:
    /// inside the body the name keeps meaning the value the caller passed, so a
    /// copy the body changes is a local of its own name (E0003).
    pub(crate) fn refuse_parameter_name(&mut self, name: &str, span: axle_diagnostics::Span) {
        if self.fn_ctx.scope.names_a_parameter(name) {
            self.err(SemanticError::local_reuses_parameter_name(name, span));
        }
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

    /// Context-aware assignability against the program being built, through
    /// [`crate::assignability::is_assignable_in_program`].
    pub(crate) fn is_assignable_in(
        &self,
        from: &HirType,
        to: &HirType,
        ctx: AssignContext,
    ) -> bool {
        assignability::is_assignable_in_program(&self.program, from, to, ctx)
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
    use axle_hir_exports::StdlibModule;

    use super::*;

    #[test]
    fn ids_are_monotonic() {
        let mut ctx = LowerCtx::new();
        // Node ids start above `HirNodeId::SYNTHETIC`, which is reserved for
        // nodes built outside lowering; local and param ids have no such
        // sentinel and start at zero.
        assert_eq!(ctx.alloc_hir_node_id(), HirNodeId::FIRST);
        assert_eq!(
            u32::from(ctx.alloc_hir_node_id()),
            u32::from(HirNodeId::FIRST) + 1
        );
        assert_eq!(u32::from(ctx.alloc_local_id()), 0);
        assert_eq!(u32::from(ctx.alloc_param_id()), 0);
    }

    /// The dispensation is bounded by what is *knowable*, not by who is
    /// compiling. A stdlib source analysed with no sibling view has no table
    /// to ask, so an unresolved name is dropped; the stdlib's own build is
    /// handed the pre-discovery view of every sibling, and a name that still
    /// fails there is a name that is wrong.
    ///
    /// Adding `class P : NoSuchBaseAnywhere` to a stdlib module produces a class
    /// with no parent, whose every inherited slot index is off by the base's
    /// field count, with nothing reported. `is_stdlib_module` alone answers "this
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
        use axle_hir_exports::QualifiedName;

        let mut meta = StdlibMetadata::empty();
        meta.prelude
            .free_functions
            .insert("println".into(), QualifiedName::new("std/io", "println"));

        let ctx = LowerCtx::with_stdlib_metadata(meta);
        assert!(ctx.prelude_has("println"));
    }
}
