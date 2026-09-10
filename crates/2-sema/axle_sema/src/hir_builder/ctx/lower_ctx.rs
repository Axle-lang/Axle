//! [`LowerCtx`] — the carrier struct threaded through every AST→HIR
//! conversion function. Owns the `HirProgram` under construction,
//! the accumulated [`SemanticError`] list, the monotonic id
//! generators, and the program-wide [`NamingCache`] /
//! per-function [`ScopeEnv`].

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{
    CrateId, HirCallTarget, HirExpr, HirExprKind, HirLocal, HirProgram, HirType, LocalId,
    NodeBuilder, NodeIdAllocator, StringId, TypeId,
};

use super::function_ctx::FunctionCtx;
use crate::hir_builder::exports::{CrateItem, ExportTable, ExportedStatic};
use crate::hir_builder::module_key::ModuleKey;
use crate::hir_builder::null_scope::NullKey;
use crate::hir_builder::tables::NamingCache;
use crate::hir_builder::types::UnknownExceptionPolicy;
use crate::SemanticError;
use crate::Transform;

/// Context threaded through every AST→HIR conversion function.
///
/// **Per-program vs per-function split.** Partitions the lowering
/// state into:
///
///   * Per-program state — the `HirProgram` under construction,
///     the error sink, the naming cache, the stdlib metadata, the
///     SIMD capability snapshot, the `node_ids` allocator.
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
    /// The module path this source declares its types under (`"std/net"`),
    /// or `None` when the compilation carries no module identity.
    ///
    /// Stamped onto every type declared here
    /// ([`HirProgram::type_modules`](axle_hir::HirProgram::type_modules)), so
    /// a name minted into LLVM metadata still names one type after the stdlib's
    /// per-module blobs are merged. Only the stdlib build sets it: a user
    /// program is one compilation, where a bare name cannot collide.
    pub module_path: Option<String>,
    /// `true` when the trivial-function HIR-level inliner should
    /// run after lowering. LSP / IDE callers set this to `false`
    /// so `Call` shapes survive for hover / signature-help. Default
    /// `true` (compilation paths get the perf win).
    pub inline_trivial: bool,
    /// Transforms to run without — see
    /// [`AnalyzeOptions::disabled_transforms`](crate::AnalyzeOptions). Owned,
    /// because the context outlives the caller's slice.
    pub disabled_transforms: Vec<Transform>,
    /// `true` when the optional HIR transforms run at all — see
    /// [`AnalyzeOptions::run_optional_passes`](crate::AnalyzeOptions).
    /// `false` is the `-O0` floor.
    pub run_optional_passes: bool,
    /// `true` when the post-pipeline `main_present` checker should
    /// emit `E0001` for programs lacking an entry point. CLI /
    /// codegen turn this on; LSP / partial-edit analysis flips it
    /// off so mid-edit sources don't spam diagnostics.
    pub require_main: bool,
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
    pub stdlib_meta: StdlibMetadata,

    /// SIMD capability snapshot of the compilation target. Sema's
    /// `@vectorize(width: N)` validation reads this to reject
    /// requests the host can't satisfy (E0292). `None` means no
    /// capability info was supplied — fall back to the SSE2 / NEON
    /// baseline through `SimdCapabilities::baseline()`.
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,

    /// What this build is compiling for.
    ///
    /// Read by `target::os` / `target::arch`, which lower to a constant
    /// of it. The same value `@target(…)` filtered the declarations
    /// with — one fallback, applied in `build_facts`, because an
    /// annotation that kept one body and a constant that named another
    /// target would be a program with no reading at all.
    pub target_facts: axle_common::target::TargetFacts,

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

    // Generic-instantiation state (see `stdlib_class::instantiate`).
    /// Full-monomorphisation cache, keyed `(template_id, concrete-arg identity)`.
    pub generic_instances: std::collections::HashMap<(TypeId, String), TypeId>,
    /// Generic free-function monomorphisation cache, keyed `(template fid,
    /// concrete-arg identity)` — one specialised function per type-arg tuple.
    pub free_fn_instances:
        std::collections::HashMap<(axle_hir::FunctionId, String), axle_hir::FunctionId>,
    /// Resolved bounds per generic-class param, enforced at instantiation (E0601).
    pub class_param_bounds: std::collections::HashMap<TypeId, Vec<Vec<TypeId>>>,
    /// Exact types a trait's `impl Self` table covers — lets a primitive
    /// satisfy a `<K: Trait>` bound with no class `implements`.
    pub trait_impl_self: std::collections::HashMap<TypeId, Vec<HirType>>,
    /// `try_instantiate` recursion depth (capped against runaway generics).
    pub instantiate_depth: u32,
    /// Stdlib classes whose **parent lookup** is running, by name.
    ///
    /// A class reserves its id and registers its name before it lowers
    /// anything, so every other way back into `stdlib_class::synthesize` — a
    /// field typed as its own class, a method taking it, a sibling naming it —
    /// short-circuits on `lookup_type` and needs no marker. The one re-entry
    /// that arrives *before* that registration is the class's own `extends`
    /// chain, and membership here is what stops it, with a diagnostic. The
    /// name is inserted around that single lookup and removed after it, so a
    /// descendant reached later through a field is not read as a cycle.
    pub extends_in_progress: std::collections::HashSet<String>,

    /// Stdlib classes whose `materialise` is running, by name — the classes
    /// whose `field_layouts` entry does not exist yet, since it is written on
    /// the way out. A class cannot inherit one of them: the layout lookup
    /// would answer with no fields, and every inherited access would then read
    /// the wrong offset with nothing red. Membership is the refusal;
    /// [`Self::extends_in_progress`] is what says whether the cause was a
    /// cyclic hierarchy or a parent that named its own descendant.
    pub layout_in_progress: std::collections::HashSet<String>,

    /// The crate whose declarations are currently being lowered. Stamped
    /// onto every `HirFunction` built in this pass so the symbol-mangling
    /// step can give two crates' identically-named items distinct LLVM
    /// symbols. [`CrateId::ROOT`] on the single-crate path.
    pub current_crate: CrateId,

    /// The current crate's dependency aliases — the `use <alias>::…`
    /// names mapped to the dependency's [`CrateId`]. Consulted when a
    /// path's root segment is neither a local name nor a stdlib module
    /// alias. Empty on the single-crate path.
    pub dep_aliases: std::collections::HashMap<String, CrateId>,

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
            program: HirProgram::new(),
            errors: Vec::new(),
            is_stdlib_module: false,
            module_path: None,
            inline_trivial: true,
            disabled_transforms: Vec::new(),
            run_optional_passes: true,
            require_main: true,
            naming: NamingCache::default(),
            stdlib_meta: StdlibMetadata::empty(),
            simd_capabilities: None,
            target_facts: axle_common::target::TargetFacts::host(),
            node_ids: NodeIdAllocator::new(axle_hir::HirNodeId::FIRST.0),
            fn_ctx: FunctionCtx::fresh(),
            type_param_scope: Vec::new(),
            generic_instances: std::collections::HashMap::new(),
            free_fn_instances: std::collections::HashMap::new(),
            class_param_bounds: std::collections::HashMap::new(),
            trait_impl_self: std::collections::HashMap::new(),
            instantiate_depth: 0,
            extends_in_progress: std::collections::HashSet::new(),
            layout_in_progress: std::collections::HashSet::new(),
            current_crate: CrateId::ROOT,
            dep_aliases: std::collections::HashMap::new(),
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
        self.is_stdlib_module && self.stdlib_meta.modules.is_empty()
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
        if let Some(m) = self.module_path.clone() {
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
        crate::hir_builder::types::type_param_index(&self.type_param_scope, name)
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

    /// Run `f` between balanced `scope` + `bounds_scope` push/pop.
    /// Replaces the manual push/pop pair (scope then bounds_scope on
    /// the way in, the inverse on the way out) that was scattered
    /// across the lowering helpers (block, if_stmt, while/do_while,
    /// for_loop, for_of/for_in, try_resources, lambda, match arms,
    /// catch). All four frames pop in the right order on the normal
    /// return path: `f` returns by value and production code never
    /// panics (CONV-023), so the pops always run. This is not a `Drop`
    /// guard — a panic inside `f` would skip the pops.
    pub(crate) fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.fn_ctx.scope.push();
        self.fn_ctx.bounds_scope.push();
        self.fn_ctx.null_scope.push();
        self.fn_ctx.type_scope.push();
        let r = f(self);
        self.fn_ctx.type_scope.pop();
        self.fn_ctx.null_scope.pop();
        self.fn_ctx.bounds_scope.pop();
        self.fn_ctx.scope.pop();
        r
    }

    /// Run `f` with `cond` narrowed into fresh bounds / null / type
    /// frames, then restore them. `negated = true` propagates the
    /// negation of the condition (the `else` side / a `!cond` guard).
    ///
    /// Unlike [`Self::with_scope`], this pushes only the three
    /// *narrowing* frames (`bounds_scope`, `null_scope`,
    /// `type_scope`) and intentionally leaves the lexical `scope`
    /// frame to the inner block: every caller wraps a `block::convert`
    /// (which opens its own `scope` via `with_scope`), so opening a
    /// second `scope` frame here would be redundant. The three
    /// propagations and the push/pop order are guaranteed identical
    /// across every guarded site by construction — a new narrowing
    /// frame is added here once, beside `with_scope`, rather than at
    /// each `if` / `while` / `for` site.
    ///
    /// Balanced for the normal return path: `f` returns by value and
    /// production code never panics (CONV-023), so the pops always
    /// run. This is not a `Drop` guard — a panic inside `f` would skip
    /// the pops.
    pub(crate) fn with_narrowed_guard<R>(
        &mut self,
        cond: &HirExpr,
        negated: bool,
        f: impl FnOnce(&mut LowerCtx) -> R,
    ) -> R {
        use crate::hir_builder::bounds::propagate;
        use crate::hir_builder::{null_propagate, type_propagate};

        self.fn_ctx.bounds_scope.push();
        self.fn_ctx.null_scope.push();
        self.fn_ctx.type_scope.push();
        if negated {
            propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.bounds_scope);
            null_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.null_scope);
            type_propagate::propagate_from_negated_condition(cond, &mut self.fn_ctx.type_scope);
        } else {
            propagate::propagate_from_condition(cond, &mut self.fn_ctx.bounds_scope);
            null_propagate::propagate_from_condition(cond, &mut self.fn_ctx.null_scope);
            type_propagate::propagate_from_condition(cond, &mut self.fn_ctx.type_scope);
        }
        let r = f(self);
        self.fn_ctx.type_scope.pop();
        self.fn_ctx.null_scope.pop();
        self.fn_ctx.bounds_scope.pop();
        r
    }

    /// Run `f` with `key` proven non-null in a fresh narrowing frame.
    ///
    /// The single-binding sibling of [`Self::with_narrowed_guard`]: that one
    /// reads a condition the source wrote, this one records a proof the
    /// *desugar* holds — the `?.` guard builds its member only on the branch
    /// where the receiver's temp is known non-null, and says so here.
    ///
    /// Recording it as a narrowing rather than by handing the member builder a
    /// pre-peeled type is the load-bearing part: a read of the binding then
    /// takes the ordinary narrowed path, which peels a `T | null` by emitting
    /// a `CastKind::NullableUnwrap` — the only reading that reaches past the
    /// present-flag of a tagged `{ i1, T }` pair.
    ///
    /// Balanced for the normal return path, on the same terms as its two
    /// siblings above: `f` returns by value and production code never panics
    /// (CONV-023), so the pop always runs. This is not a `Drop` guard.
    pub(crate) fn with_proven_non_null<R>(
        &mut self,
        key: NullKey,
        f: impl FnOnce(&mut LowerCtx) -> R,
    ) -> R {
        self.fn_ctx.null_scope.push();
        self.fn_ctx.null_scope.mark_non_null(key);
        let r = f(self);
        self.fn_ctx.null_scope.pop();
        r
    }

    /// Push an error onto the sink without aborting.
    pub(crate) fn err(&mut self, e: SemanticError) {
        self.errors.push(e);
    }

    /// `true` when lowering inside an `unsafe { … }` block — the only
    /// context where raw-pointer operations (deref of `ptr<T>`,
    /// `i64 ↔ ptr` casts) are accepted. Read by the raw-op gates in
    /// `expr::coerce::type_ops` and `expr::access_grp`.
    pub(crate) fn in_unsafe(&self) -> bool {
        self.fn_ctx.unsafe_depth > 0
    }

    /// Run `f` with the `unsafe` nesting depth bumped by one, then
    /// restore it. Balanced for the normal return path: `f` returns by
    /// value and production code never panics (CONV-023), so the
    /// decrement always runs. This is not a `Drop` guard — a panic
    /// inside `f` would leave the depth bumped; `begin_function` resets
    /// it to 0 for the next function regardless (see `FunctionCtx`).
    pub(crate) fn with_unsafe<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
        self.fn_ctx.unsafe_depth += 1;
        let r = f(self);
        self.fn_ctx.unsafe_depth -= 1;
        r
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
}

impl NodeBuilder for LowerCtx {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        &mut self.node_ids
    }
}

impl LowerCtx {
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
            let _ = crate::hir_builder::expr::convert_expression(self, a);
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

    /// Render a `(from, to)` type pair for a cast / coercion diagnostic —
    /// the paired form of [`pretty_type`], so a rejection site that names
    /// both ends reads `let (from_p, to_p) = ctx.pretty_pair(&a, &b);`
    /// rather than two separate calls.
    pub(crate) fn pretty_pair(&self, from: &HirType, to: &HirType) -> (String, String) {
        (self.pretty_type(from), self.pretty_type(to))
    }

    /// Drain the per-function `current_locals` buffer. Called at the
    /// end of `function::convert_*` when assembling the `HirFunction`.
    pub(crate) fn take_current_locals(&mut self) -> Vec<HirLocal> {
        std::mem::take(&mut self.fn_ctx.current_locals)
    }

    /// The *subtype* relation: `true` when `sub` is `sup`, a
    /// (transitive) subclass of a class `sup`, OR a class implementing
    /// a trait `sup`. Does **not** recognise trait →
    /// super-trait beyond identity (see `features.md` §5.10). Wraps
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
        from: &HirType,
        to: &HirType,
        ctx: crate::assignability::AssignContext,
    ) -> bool {
        crate::assignability::is_assignable_checked(from, to, ctx, |sub, sup| {
            self.is_subclass_or_same(sub, sup)
        })
    }

    /// Emit the diagnostic for a call argument whose type isn't
    /// assignable to its parameter slot. A lossy `float → int` flow
    /// gets the dedicated [`SemanticError::implicit_float_to_int_forbidden`]
    /// — the same verdict the surface `as` cast produces — so the two
    /// coercion paths stay consistent; every other mismatch falls back
    /// to the generic [`SemanticError::argument_type_mismatch`].
    pub(crate) fn err_argument_mismatch(
        &mut self,
        from: &axle_hir::HirType,
        to: &axle_hir::HirType,
        span: axle_diagnostics::Span,
    ) {
        let from_p = self.pretty_type(from);
        let to_p = self.pretty_type(to);
        if from.is_float() && to.is_integer() {
            self.err(SemanticError::implicit_float_to_int_forbidden(
                &from_p, &to_p, span,
            ));
        } else {
            // `expected` is the parameter slot (`to`), `found` is the argument
            // that was passed (`from`) — the natural reading of a call
            // mismatch. (`from` flows into `to`, so the assignability order is
            // the reverse of the diagnostic's.)
            self.err(SemanticError::argument_type_mismatch(&to_p, &from_p, span));
        }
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
    use crate::hir_builder::bounds::PlaceKey;

    #[test]
    fn ids_are_monotonic() {
        let mut ctx = LowerCtx::new();
        // Node ids start above `HirNodeId::SYNTHETIC`, which is reserved for
        // nodes built outside lowering; local and param ids have no such
        // sentinel and start at zero.
        assert_eq!(ctx.alloc_hir_node_id(), axle_hir::HirNodeId::FIRST);
        assert_eq!(ctx.alloc_hir_node_id().0, axle_hir::HirNodeId::FIRST.0 + 1);
        assert_eq!(ctx.alloc_local_id().0, 0);
        assert_eq!(ctx.alloc_param_id().0, 0);
    }

    /// The `unsafe` gate state: `with_unsafe` raises the depth (so the
    /// raw-pointer ops are accepted), nests, and restores it on exit.
    #[test]
    fn with_unsafe_raises_and_restores_depth() {
        let mut ctx = LowerCtx::new();
        assert!(!ctx.in_unsafe());
        ctx.with_unsafe(|ctx| {
            assert!(ctx.in_unsafe());
            ctx.with_unsafe(|ctx| assert!(ctx.in_unsafe()));
            assert!(
                ctx.in_unsafe(),
                "outer unsafe still active after nested pop"
            );
        });
        assert!(!ctx.in_unsafe(), "depth restored to zero on exit");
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

        ctx.is_stdlib_module = true;
        assert!(
            ctx.may_drop_unresolved_name(),
            "a stdlib source with no module view has no table to ask"
        );

        ctx.stdlib_meta
            .modules
            .push(axle_hir::stdlib_metadata::StdlibModule {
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
        ctx.is_stdlib_module = true;
        assert!(matches!(
            ctx.unknown_exception_policy(),
            UnknownExceptionPolicy::Degrade
        ));
        ctx.stdlib_meta
            .modules
            .push(axle_hir::stdlib_metadata::StdlibModule {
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

    /// `lookup_type_or_err` on an unregistered name emits E0014 and
    /// returns `None` — it must never mint a `TypeId(0)` sentinel
    /// (CONV-025).
    #[test]
    fn test_lookup_type_or_err_unknown_emits_e0014_and_returns_none() {
        use crate::error::ErrorCode;

        let mut ctx = LowerCtx::new();
        let got = ctx.lookup_type_or_err("Inconnu", axle_diagnostics::Span::dummy());
        assert!(got.is_none(), "unknown type must resolve to None");
        assert!(
            ctx.errors.iter().any(|e| e.code == ErrorCode::E0014),
            "an unknown type must surface E0014; got {:#?}",
            ctx.errors
        );
    }

    /// `walk_args_for_errors` type-checks each argument for its side
    /// effects (diagnostic accumulation) even though the produced
    /// `HirExpr`s are discarded — an undefined identifier argument must
    /// land an error in the sink.
    #[test]
    fn test_walk_args_for_errors_accumulates_diagnostics() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let bad = Expression::new(
            ExpressionKind::Identifier("ghost".to_string()),
            axle_diagnostics::Span::dummy(),
            NodeId::new(0),
        );
        assert!(ctx.errors.is_empty());
        ctx.walk_args_for_errors(std::slice::from_ref(&bad));
        assert!(
            !ctx.errors.is_empty(),
            "an undefined-identifier argument must accumulate a diagnostic"
        );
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

    // --- with_narrowed_guard ---------------------------------------
    //
    // These pin the iso-semantic contract the helper extracted from the
    // four manual `if` / `while` / `for` sites: it opens fresh
    // bounds/null/type frames, propagates the (optionally negated)
    // condition into them, runs the closure, then pops all three —
    // leaving the lexical `scope` frame untouched.

    /// Build `local <op> literal` as a comparison `HirExpr`, using the
    /// carrier's own node-id allocator so the node is well-formed.
    fn cmp(ctx: &mut LowerCtx, id: axle_hir::LocalId, op: axle_hir::CmpOp, n: i128) -> HirExpr {
        let lhs = ctx.make_expr(
            axle_diagnostics::Span::dummy(),
            HirType::I64,
            HirExprKind::Local(id),
        );
        let rhs = ctx.make_expr(
            axle_diagnostics::Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(n),
        );
        ctx.make_expr(
            axle_diagnostics::Span::dummy(),
            HirType::Bool,
            HirExprKind::CmpBinary(axle_hir::HirCmpBinary {
                signedness: axle_hir::ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
            }),
        )
    }

    /// `i < 10` narrows the bounds frame to `hi == 10` *inside* the
    /// closure, and the narrowing is gone after the guard pops.
    #[test]
    fn with_narrowed_guard_narrows_then_restores_bounds() {
        let mut ctx = LowerCtx::new();
        let id = axle_hir::LocalId::new(0);
        let cond = cmp(&mut ctx, id, axle_hir::CmpOp::Less, 10);

        assert!(ctx
            .fn_ctx
            .bounds_scope
            .range_of(PlaceKey::local(id))
            .is_none());
        ctx.with_narrowed_guard(&cond, false, |ctx| {
            let r = ctx
                .fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .expect("guard propagated a range for the local");
            assert_eq!(r.hi, Some(10), "`i < 10` tightens the upper bound");
        });
        assert!(
            ctx.fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .is_none(),
            "narrowing must not leak into the parent frame"
        );
    }

    /// The negated path mirrors the manual else-branch: `!(i < 10)`
    /// propagates `i >= 10`, i.e. a *lower* bound of 10.
    #[test]
    fn with_narrowed_guard_negated_propagates_negation() {
        let mut ctx = LowerCtx::new();
        let id = axle_hir::LocalId::new(0);
        let cond = cmp(&mut ctx, id, axle_hir::CmpOp::Less, 10);

        ctx.with_narrowed_guard(&cond, true, |ctx| {
            let r = ctx
                .fn_ctx
                .bounds_scope
                .range_of(PlaceKey::local(id))
                .expect("negated guard propagated a range for the local");
            assert_eq!(r.lo, Some(10), "`!(i < 10)` tightens the lower bound");
        });
    }

    /// All three narrowing frames are pushed inside the guard and
    /// balanced on exit. The helper deliberately does not touch the
    /// lexical `scope` frame (left to the inner block), so only the
    /// three narrowing scopes are asserted here.
    #[test]
    fn with_narrowed_guard_balances_all_three_frames() {
        let mut ctx = LowerCtx::new();
        let id = axle_hir::LocalId::new(0);
        let cond = cmp(&mut ctx, id, axle_hir::CmpOp::Less, 10);

        let bounds_before = ctx.fn_ctx.bounds_scope.frame_count();
        let null_before = ctx.fn_ctx.null_scope.frame_count();
        let type_before = ctx.fn_ctx.type_scope.frame_count();

        ctx.with_narrowed_guard(&cond, false, |ctx| {
            assert_eq!(
                ctx.fn_ctx.bounds_scope.frame_count(),
                bounds_before + 1,
                "a fresh bounds frame is pushed inside the guard"
            );
            assert_eq!(ctx.fn_ctx.null_scope.frame_count(), null_before + 1);
            assert_eq!(ctx.fn_ctx.type_scope.frame_count(), type_before + 1);
        });

        assert_eq!(ctx.fn_ctx.bounds_scope.frame_count(), bounds_before);
        assert_eq!(ctx.fn_ctx.null_scope.frame_count(), null_before);
        assert_eq!(ctx.fn_ctx.type_scope.frame_count(), type_before);
    }
}
