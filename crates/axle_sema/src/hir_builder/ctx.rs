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
use axle_hir::stdlib_metadata::{HirFunctionExport, InternalRole, StdlibMetadata};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirLocal, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    HirType, LocalId, MethodId, ParamId, StringId, TypeId,
};
use std::collections::{HashMap, HashSet};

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

/// Grouped naming / layout tables threaded through every AST→HIR
/// conversion function. Audit v5 Phase K / §19.2: these seven
/// HashMaps used to hang off `SemaCtx` directly, scattering
/// declaration-related lookups across the file. Grouping them into
/// a single struct keeps the surface of `SemaCtx` focused on
/// per-function state (scope, current locals, id generators) and
/// makes it obvious at a glance which data lives across the whole
/// program.
#[derive(Default)]
pub struct NamingCache {
    /// Top-level type name → `TypeId`. Populated by the pre-pass
    /// in `build_hir` so declaration order no longer matters.
    pub types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`. Same pre-pass as
    /// `types_by_name`.
    pub functions_by_name: HashMap<String, FunctionId>,
    /// Top-level imported name (either raw or `as`-aliased) →
    /// original name. `import { println as log } from "std/io"`
    /// registers `"log" → "println"`; subsequent `log(…)` calls
    /// in `function_call` lookup their target through this map
    /// before surfacing an undefined-variable diagnostic.
    /// Non-stdlib imports stay opaque — the target resolves to a
    /// placeholder `HirCallTarget::Import` at link time.
    pub imports_by_name: HashMap<String, String>,
    /// Top-level `let x : T = …;` declarations — seeded as the
    /// `HirGlobal` entries get pushed to `HirProgram::globals`.
    /// Identifier resolution in nested scopes looks through this map
    /// to emit `HirExprKind::Global(id)` instead of the old
    /// `Local(u32::MAX)` sentinel (audit C2 / BUG-SEMA-02). The
    /// value is `(GlobalId, declared_ty)`.
    pub globals_by_name: HashMap<String, (axle_hir::GlobalId, HirType)>,
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// Method table for every class TypeId. Maps method name to
    /// the pair `(MethodId, FunctionId)` — the `MethodId` is the
    /// position in the class's method list; the `FunctionId` is
    /// where the body lives on `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,
    /// TypeIds that correspond to `class` declarations (as opposed
    /// to `struct`). Used by `resolve_type` to emit
    /// `HeapOwned(User(id))` instead of bare `User(id)` for named
    /// class types — classes are always reference types in Axle.
    pub class_type_ids: HashSet<TypeId>,
    /// TypeIds synthesised by `stdlib_class::synthesize` for classes
    /// that the native FFI side represents as an i32 handle
    /// (`AtomicInteger`, `Thread`, `File`, channels, …). Lowered by
    /// `axle_codegen::hir_codegen::types` to LLVM `i32` rather than
    /// a struct pointer, so method calls pass the handle verbatim
    /// and `new Foo(args)` routes directly to `_new(args)` →
    /// handle. Not added to `class_type_ids` so `resolve_type`
    /// skips the `HeapOwned` wrap — the class **is** the handle.
    pub stdlib_handle_classes: HashSet<TypeId>,
    /// Pre-resolved return types keyed by `FunctionId`. Filled by
    /// `preregister_signatures` between `preregister_ids` and
    /// `lower_declarations`. Lets `calls::resolve_return_type` honour
    /// forward references (e.g. `let x : i32 = helper()` when
    /// `helper` is declared later in the file) without waiting for
    /// the body walk to populate `program.functions[fid]`.
    pub fn_return_types: HashMap<FunctionId, HirType>,
}

/// Opaque snapshot of the per-function fields of [`SemaCtx`]. Captured
/// by [`SemaCtx::save_function_state`] before lowering a nested
/// declaration, restored by [`SemaCtx::restore_function_state`] once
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
    /// Grouped naming / layout tables — see [`NamingCache`].
    pub naming: NamingCache,
    /// Audit `AXLE_STDLIB_REFONTE.md` §6.1 / §10.5 — serialized
    /// stdlib shape used for:
    ///   1. Prelude injection (free fns like `println`, `exit`
    ///      auto-visible in every user file).
    ///   2. Internal-role lookups (`spawn` → `__spawn_task` etc.,
    ///      audit §9.2).
    ///
    /// `SemaCtx::new()` leaves this empty — the single source of
    /// truth is `axle_stdlib/axle/prelude.toml`, serialized into
    /// `stdlib_meta.bin` at stdlib-build time and injected by
    /// callers through [`SemaCtx::with_stdlib_metadata`]
    /// (production path: `axle_cli::pipeline::stdlib_metadata`).
    /// Tests that need prelude behaviour must inject their own
    /// metadata; there is no hardcoded fallback list in sema.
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
            naming: NamingCache::default(),
            stdlib_meta: StdlibMetadata::empty(),
            current_class: None,
            current_self_param: None,
            next_hir_node_id: 0,
            next_local_id: 0,
            next_param_id: 0,
        }
    }

    /// Construct a `SemaCtx` that uses the supplied
    /// `StdlibMetadata`. Preferred over [`Self::new`] when the
    /// caller already owns a real stdlib metadata blob (e.g.
    /// deserialized from `stdlib_meta.bin`).
    pub fn with_stdlib_metadata(meta: StdlibMetadata) -> Self {
        let mut ctx = Self::new();
        ctx.stdlib_meta = meta;
        ctx
    }

    /// Return `true` if `name` is a prelude free function.
    /// Audit §9.1. Equivalent to
    /// `self.stdlib_meta.prelude.free_functions.contains_key(name)`.
    pub fn prelude_has(&self, name: &str) -> bool {
        self.stdlib_meta.prelude.free_functions.contains_key(name)
    }

    /// Audit §9.2 — locate the stdlib fn backing a compiler-
    /// lowered language construct (`spawn`, `await`,
    /// `__string_concat`, …). Returns `None` if the metadata
    /// doesn't have an entry for the role (which means the
    /// stdlib hasn't exposed it yet; codegen still falls back to
    /// its inline lowering).
    pub fn lookup_internal(&self, role: InternalRole) -> Option<&HirFunctionExport> {
        let qn = self.stdlib_meta.internal_functions.get(&role)?;
        self.stdlib_meta.lookup_function(&qn.module, &qn.name)
    }
}

impl SemaCtx {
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
    /// resets every `function::convert_*` needs at the top (audit
    /// V4 §15.1 prep — the HirFunctionBuilder will eventually absorb
    /// this; meanwhile we keep the pattern in one place).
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

    /// Convenience: allocate a fresh [`HirNodeId`] and wrap `kind` + `ty` + `span`
    /// into a [`HirExpr`]. Removes the recurring
    /// `HirExpr::new(ctx.alloc_hir_node_id(), span, ty, kind)` boilerplate
    /// (audit V3 Phase 7 / C-14 helper extraction).
    pub fn make_expr(&mut self, span: axle_common::Span, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(self.alloc_hir_node_id(), span, ty, kind)
    }

    /// Convenience: allocate a fresh [`HirNodeId`] and produce an
    /// `HirExpr::Error` placeholder — used when an expression cannot be
    /// lowered (undefined type, missing symbol, …).
    pub fn make_error(&mut self, span: axle_common::Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.alloc_hir_node_id(), span, ty)
    }

    /// Convenience: wrap a `HirStmtKind` with a span into a `HirStmt`.
    /// Parallel to `make_expr` — removes the recurring `HirStmt::new(kind, span)`
    /// boilerplate at call sites (C-14 / §22.3).
    pub fn make_stmt(&self, span: axle_common::Span, kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, span)
    }

    /// Look up a type by name, emitting `E0014` on miss and returning
    /// `None`. Callers in a position to early-return use let-else;
    /// callers that must synthesise a placeholder wrap with
    /// `.unwrap_or(TypeId::new(0))` — the miss already produced a
    /// diagnostic so compilation will abort before codegen consumes
    /// the sentinel (audit V4 §14.2).
    pub fn lookup_type_or_err(
        &mut self,
        name: &str,
        span: axle_common::Span,
    ) -> Option<TypeId> {
        match self.naming.types_by_name.get(name).copied() {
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
    /// (so their own errors surface in the same compile pass) even
    /// though the containing expression is being discarded (audit
    /// V4 §14.2 / §17.1).
    pub fn walk_args_for_errors(&mut self, args: &[axle_ast::Expression]) {
        for a in args {
            let _ = super::expr::convert_expression(self, a);
        }
    }

    /// Look up a top-level function by bare name, emitting `E0002`
    /// (undefined variable) on miss. Callers use let-else to early-return
    /// when the name fails to resolve (audit V4 §14.2).
    pub fn lookup_function_or_err(
        &mut self,
        name: &str,
        span: axle_common::Span,
    ) -> Option<axle_hir::FunctionId> {
        match self.naming.functions_by_name.get(name).copied() {
            Some(id) => Some(id),
            None => {
                self.err(SemanticError::undefined_variable(name, span));
                None
            }
        }
    }

    /// Look up a type by name without emitting a diagnostic. Used by
    /// lowerers that already emitted their own (or by best-effort
    /// fallbacks in passes where a missing type is expected). Audit
    /// v5 §18.1.
    pub fn lookup_type(&self, name: &str) -> Option<TypeId> {
        self.naming.types_by_name.get(name).copied()
    }

    /// Reverse-lookup: read the declared name of a user type out of
    /// `program.types`. `None` if the id hasn't been registered yet.
    /// Used by [`SemaCtx::pretty_type`] to surface readable names in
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
    /// registered yet. Lets call sites stop repeating the
    /// `type_name(id).map(…).unwrap_or_else(|| format!("TypeId({})", id.0))`
    /// chain (audit X3).
    pub fn pretty_type_id(&self, id: TypeId) -> String {
        self.type_name(id)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("TypeId({})", id.0))
    }

    /// Pretty-print a [`HirType`] for user-facing diagnostics.
    /// Replaces `format!("{:?}", …)` usage that leaked internal
    /// `TypeId(3)` notation into error messages (BUG-SEMA-23).
    ///
    /// Recurses through pointer / collection wrappers so a
    /// `HeapOwned(User(TypeId(3)))` shows as `Point*`, not
    /// `HeapOwned(User(TypeId(3)))`.
    pub fn pretty_type(&self, ty: &axle_hir::HirType) -> String {
        use axle_hir::HirType as T;
        match ty {
            T::I8 => "i8".into(),
            T::I16 => "i16".into(),
            T::I32 => "i32".into(),
            T::I64 => "i64".into(),
            T::F32 => "f32".into(),
            T::F64 => "f64".into(),
            T::Bool => "bool".into(),
            T::Char => "char".into(),
            T::String => "String".into(),
            T::Unit => "void".into(),
            T::Error => "<type error>".into(),
            T::User(id) => self.pretty_type_id(*id),
            T::HeapOwned(inner) => format!("{}*", self.pretty_type(inner)),
            T::HeapShared(inner) => format!("shared<{}>", self.pretty_type(inner)),
            T::Borrow(inner) => format!("&{}", self.pretty_type(inner)),
            T::ArenaRef(inner, _) => format!("arena<{}>", self.pretty_type(inner)),
            T::Nullable(inner) => format!("{}?", self.pretty_type(inner)),
            T::Array { elem, .. } => format!("Array<{}>", self.pretty_type(elem)),
            T::Tuple(elems) => {
                let parts: Vec<String> =
                    elems.iter().map(|t| self.pretty_type(t)).collect();
                format!("({})", parts.join(", "))
            }
            T::Range(inner) => format!("Range<{}>", self.pretty_type(inner)),
            T::Future(inner) => format!("Future<{}>", self.pretty_type(inner)),
            T::AsyncFuture(inner) => format!("AsyncFuture<{}>", self.pretty_type(inner)),
            T::Function(sig) => {
                let params: Vec<String> = sig
                    .params
                    .iter()
                    .map(|t| self.pretty_type(t))
                    .collect();
                format!(
                    "fn({}) : {}",
                    params.join(", "),
                    self.pretty_type(&sig.return_type)
                )
            }
        }
    }

    /// Drain the per-function `current_locals` buffer. Called at the
    /// end of `function::convert_*` when assembling the `HirFunction`.
    /// Audit v5 §18.1.
    pub(crate) fn take_current_locals(&mut self) -> Vec<HirLocal> {
        std::mem::take(&mut self.current_locals)
    }

    /// Walk a class's `base` chain and decide whether `sub` is the
    /// same as, or a subclass of, `sup`. Audit D7 / BUG-SEMA-18: the
    /// old `is_assignable` rule accepted *any* User↔User pair; real
    /// subclass assignability needs this walk. Called by
    /// [`is_assignable_in`](Self::is_assignable_in) before delegating
    /// to the context-free core.
    ///
    /// Non-class user types (struct, interface, enum, alias) only
    /// accept the identity case — there's no inheritance chain to
    /// walk. A cycle (malformed HIR) bails after 64 steps to keep
    /// the predicate total.
    pub fn is_subclass_or_same(&self, sub: TypeId, sup: TypeId) -> bool {
        if sub == sup {
            return true;
        }
        let mut cur = sub;
        for _ in 0..64 {
            let Some((_, def)) = self.program.types.iter().find(|(id, _)| *id == cur) else {
                return false;
            };
            match def {
                axle_hir::HirTypeDef::Class {
                    base: Some(base), ..
                } => {
                    if *base == sup {
                        return true;
                    }
                    cur = *base;
                }
                _ => return false,
            }
        }
        false
    }

    /// Context-aware assignability check that knows about the class
    /// hierarchy. Delegates to
    /// [`crate::assignability::is_assignable_with_class_base`] so the
    /// User↔User arm walks the `base` chain via
    /// [`Self::is_subclass_or_same`].
    ///
    /// Callers migrate from the bare `is_assignable(&f, &t, ctx)` to
    /// `ctx.is_assignable_in(&f, &t, ctx)` so subclass rules take
    /// effect uniformly.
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

    // Audit §10 — no hardcoded stdlib fallback in sema.
    // `SemaCtx::new()` starts with `StdlibMetadata::empty()`;
    // callers inject the real blob via `with_stdlib_metadata`.

    #[test]
    fn default_ctx_has_no_prelude_or_internals() {
        let ctx = SemaCtx::new();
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

        let ctx = SemaCtx::with_stdlib_metadata(meta);
        assert!(ctx.prelude_has("println"));
        let f = ctx
            .lookup_internal(InternalRole::StringConcat)
            .expect("StringConcat must resolve from injected metadata");
        assert_eq!(f.name, "__string_concat");
    }
}
