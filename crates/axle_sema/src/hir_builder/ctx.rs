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
use axle_hir::stdlib_metadata::{
    HirFunctionExport, HirTypeRef, InternalRole, PreludeSpec, QualifiedName, StdlibMetadata,
    Visibility as MetaVisibility,
};
use axle_hir::{
    FunctionId, HirLocal, HirNodeId, HirProgram, HirType, LocalId, MethodId, ParamId, StringId,
    TypeId,
};
use std::collections::HashMap;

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
    /// Top-level type name → `TypeId`. Populated by the pre-pass
    /// in `build_hir` so declaration order no longer matters.
    pub types_by_name: HashMap<String, TypeId>,
    /// Top-level function name → `FunctionId`. Same pre-pass as
    /// `types_by_name`.
    pub functions_by_name: HashMap<String, FunctionId>,
    /// Field layout for every struct / class TypeId. The entry's
    /// position in the Vec is its HIR `Field.index`.
    pub field_layouts: HashMap<TypeId, Vec<FieldLayoutEntry>>,
    /// Method table for every class TypeId. Maps method name to
    /// the pair `(MethodId, FunctionId)` — the `MethodId` is the
    /// position in the class's method list; the `FunctionId` is
    /// where the body lives on `HirProgram.functions`.
    pub method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>,
    /// Audit `AXLE_STDLIB_REFONTE.md` §6.1 / §10.5 — serialized
    /// stdlib shape. Sema consumes this for:
    ///   1. Prelude injection (free fns like `println`, `exit`
    ///      auto-visible in every user file).
    ///   2. Internal-role lookups (`spawn` → `__spawn_task` etc.,
    ///      audit §9.2).
    /// Today the value is built inline by `SemaCtx::new()` from
    /// `axle_common::PRELUDE_FREE_FUNCTIONS` — a behavioural
    /// fallback until the stdlib `build.rs` serializes a real
    /// `stdlib_meta.bin`. Callers that already have a full
    /// `StdlibMetadata` (tests, `axle.exe` once S.7/S.8 land) can
    /// use [`SemaCtx::with_stdlib_metadata`] to inject it
    /// directly.
    pub stdlib_meta: StdlibMetadata,

    /// `Some(class_id)` while lowering the body of a class method,
    /// else `None`. Set by `function::convert_method` around the
    /// body walk so `identifier::check` can resolve a bare name
    /// (`closed`) as an implicit `self.closed` when the
    /// current class has a field of that name.
    pub current_class: Option<TypeId>,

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
            types_by_name: HashMap::new(),
            functions_by_name: HashMap::new(),
            field_layouts: HashMap::new(),
            method_tables: HashMap::new(),
            stdlib_meta: fallback_stdlib_metadata(),
            current_class: None,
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

/// Build a best-effort `StdlibMetadata` from the hardcoded
/// constants in `axle_common::stdlib`. Stays in sync with
/// `axle/prelude.toml` by hand — the real metadata emitter
/// (audit §5.6 / S.7) will replace this fallback entirely.
fn fallback_stdlib_metadata() -> StdlibMetadata {
    let mut meta = StdlibMetadata::empty();

    // Prelude free functions — mirrors `PRELUDE_FREE_FUNCTIONS`.
    // Every prelude free fn also gets a stub `HirFunctionExport`
    // on a synthetic `std/prelude` module so `lookup_function`
    // returns something; tiny cost, big convenience.
    let mut prelude_module = axle_hir::stdlib_metadata::StdlibModule {
        path: "std/prelude".to_string(),
        hir: axle_hir::stdlib_metadata::HirModuleExport::default(),
    };

    for name in axle_common::PRELUDE_FREE_FUNCTIONS {
        // Source module comes from `prelude.toml`'s assignments
        // (kept in a small table here as the shim until a real
        // prelude parser lands).
        let source_module = match *name {
            "print" | "println" => "std/io",
            "exit" | "sleep" | "now" => "std/system",
            _ => "std/prelude",
        };
        meta.prelude.free_functions.insert(
            (*name).to_string(),
            QualifiedName::new(source_module, *name),
        );
        prelude_module.hir.functions.push(HirFunctionExport {
            name: (*name).to_string(),
            params: Vec::new(),
            return_type: HirTypeRef::Void,
            throws: Vec::new(),
            is_native: true,
            ffi_symbol: Some(format!(
                "__axle_stdlib_{}_{}",
                source_module.trim_start_matches("std/"),
                name
            )),
            visibility: MetaVisibility::Public,
        });
    }
    meta.modules.push(prelude_module);

    // Internal roles — kept in sync with `axle/prelude.toml`
    // `[internal]`. For each role we also push a stub
    // `HirFunctionExport` onto the declaring module so
    // `StdlibMetadata::lookup_function(module, name)` (and
    // therefore `lookup_internal`) returns a useful handle.
    let internals: &[(InternalRole, &str, &str)] = &[
        (InternalRole::SpawnTask, "std/concurrent", "__spawn_task"),
        (InternalRole::AwaitFuture, "std/concurrent", "__await_future"),
        (
            InternalRole::MakeAsyncFuture,
            "std/concurrent",
            "__make_async_future",
        ),
        (InternalRole::StringConcat, "std/io", "__string_concat"),
        (
            InternalRole::ArrayIndexGet,
            "std/collections",
            "__array_index_get",
        ),
        (
            InternalRole::ArrayIndexSet,
            "std/collections",
            "__array_index_set",
        ),
    ];

    for (role, module, name) in internals {
        meta.internal_functions
            .insert(*role, QualifiedName::new(*module, *name));

        // Ensure the target module exists, then append the fn stub.
        let module_path = module.to_string();
        let entry_idx = meta
            .modules
            .iter()
            .position(|m| m.path == module_path)
            .unwrap_or_else(|| {
                meta.modules.push(axle_hir::stdlib_metadata::StdlibModule {
                    path: module_path.clone(),
                    hir: axle_hir::stdlib_metadata::HirModuleExport::default(),
                });
                meta.modules.len() - 1
            });
        meta.modules[entry_idx].hir.functions.push(HirFunctionExport {
            name: (*name).to_string(),
            params: Vec::new(),
            return_type: HirTypeRef::Void,
            throws: Vec::new(),
            is_native: true,
            ffi_symbol: Some(format!(
                "__axle_stdlib_{}_{}",
                module.trim_start_matches("std/"),
                name
            )),
            visibility: MetaVisibility::Public,
        });
    }

    // Unused in the shim, silence the warning.
    let _ = PreludeSpec::default;
    meta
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

    // S.9 — fallback stdlib metadata.

    #[test]
    fn default_ctx_knows_every_prelude_name() {
        let ctx = SemaCtx::new();
        for name in axle_common::PRELUDE_FREE_FUNCTIONS {
            assert!(
                ctx.prelude_has(name),
                "prelude fallback missing `{}`",
                name
            );
        }
    }

    #[test]
    fn default_ctx_maps_string_concat_to_std_io() {
        let ctx = SemaCtx::new();
        let f = ctx
            .lookup_internal(InternalRole::StringConcat)
            .expect("StringConcat must resolve via fallback");
        assert_eq!(f.name, "__string_concat");
    }

    #[test]
    fn custom_metadata_replaces_fallback() {
        let meta = StdlibMetadata::empty();
        let ctx = SemaCtx::with_stdlib_metadata(meta);
        // Empty metadata → no prelude entries.
        assert!(!ctx.prelude_has("println"));
        assert!(ctx.lookup_internal(InternalRole::StringConcat).is_none());
    }
}
