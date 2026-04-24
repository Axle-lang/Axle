//! Synthesise HIR declarations for stdlib classes referenced via
//! `import { Foo } from "std/bar";`.
//!
//! User code imports Axle-visible class names from modules the
//! stdlib has precompiled into `stdlib.bc`. The stdlib's own
//! `.axle` sources define those classes, but user compilation
//! units never see them — sema only has access to the serialised
//! metadata in `StdlibMetadata`. Without this pass, any
//! `let x : AtomicInteger = …` emits `E0014 Undefined type`
//! because `types_by_name` never learns the class exists.
//!
//! For every import item that matches a class in the stdlib
//! metadata, this module:
//!
//! 1. Allocates a fresh [`TypeId`] and pushes a
//!    [`HirTypeDef::Class`] onto `program.types` with the field
//!    layout from [`HirClassExport`].
//! 2. Looks up each method name in the same module's
//!    `functions` list, synthesises a `native` [`HirFunction`]
//!    with the mangled FFI symbol as its `name`, and registers
//!    it against both `functions_by_name` and the class's
//!    `method_tables` entry. Also synthesises a `_new` ctor
//!    routed to `__axle_stdlib_<module>_<Class>_new` (signature
//!    mirrored from the `<lowerFirst(name)>New` factory).
//! 3. Records the class in `types_by_name`,
//!    `stdlib_handle_classes` (NOT `class_type_ids` — see the
//!    note on representation below), and `field_layouts` so
//!    `resolve_type` returns a bare `User(id)` and codegen's
//!    `type_mapper` lowers that id to LLVM `i32`.
//!
//! Stdlib classes are **handle-backed**: every instance is an i32
//! registry index owned by the Rust FFI side. Unlike regular user
//! classes, no struct is ever allocated on the Axle side — the
//! `type_mapper`'s `stdlib_handle_classes` check short-circuits
//! `User(id)` lowering to `i32`. `new Foo(args)` routes directly
//! to the native `_new` via `allocation::stdlib_handle_new`.
//!
//! Field and parameter types carried as `HirTypeRef::User(name)`
//! are resolved against `types_by_name`; when the referenced
//! class hasn't been synthesised yet, [`HirType::Unit`] is
//! substituted. Callers concerned about transitive class
//! references should import the dependent class first — no
//! recursion is attempted here (would complicate cycle handling
//! for a feature MVP).

use super::ctx::{FieldLayoutEntry, MethodEntry, SemaCtx};
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::stdlib_metadata::{HirClassExport, HirFunctionExport, HirTypeRef};
use axle_hir::{
    FunctionId, HirBlock, HirField, HirFunction, HirParameter, HirType, HirTypeDef, MethodId,
    TypeId,
};

/// Synthesise the class named `class_name` if the stdlib metadata
/// knows about it. Returns the newly-allocated [`TypeId`] on hit
/// and `None` if no matching class exists.
///
/// Safe to call redundantly — if `types_by_name` already has the
/// name, the existing id is returned.
pub(super) fn synthesize(ctx: &mut SemaCtx, class_name: &str, span: Span) -> Option<TypeId> {
    if let Some(id) = ctx.naming.types_by_name.get(class_name).copied() {
        return Some(id);
    }
    // Free-function imports (factories like `atomicIntegerNew`,
    // top-level helpers like `println`) are handled separately —
    // register a native HirFunction so `functions_by_name` can
    // resolve calls to them. Returns `None` for classes so the
    // caller can still try the class path.
    if synthesize_free_function(ctx, class_name, span) {
        return None;
    }
    let (module_path, class_export) = ctx
        .stdlib_meta
        .find_class_any_module(class_name)
        .map(|(m, c)| (m.to_string(), c.clone()))?;

    let (fields, layout) = lower_fields(ctx, &class_export, span);

    let type_id = ctx.program.push_type(HirTypeDef::Class {
        name: class_name.to_string(),
        is_abstract: false,
        base: None,
        interfaces: Vec::new(),
        fields: fields.clone(),
        methods: Vec::new(),
    });
    ctx.naming
        .types_by_name
        .insert(class_name.to_string(), type_id);
    // Stdlib classes are represented at runtime as i32 handles that
    // the native FFI registry dereferences into real Rust objects.
    // Intentionally **not** added to `class_type_ids` — that would
    // make `resolve_type` wrap the type in `HeapOwned(User(id))`
    // and emit a pointer ABI that collides with the `_new(args) ->
    // i32` / `_method(handle, args)` native surface. The
    // `stdlib_handle_classes` set is the LLVM-level marker that
    // drives `hir_codegen::types` to lower `User(id)` as `i32`.
    ctx.naming.stdlib_handle_classes.insert(type_id);
    ctx.program.stdlib_handle_classes.insert(type_id);
    ctx.naming.field_layouts.insert(type_id, layout);

    let mut method_ids =
        register_methods(ctx, type_id, class_name, &module_path, &class_export, span);
    // Also synthesise a `new` ctor — it's not declared as a method
    // in the stdlib `.axle` sources (the `class Foo { ... }` block
    // has only the non-ctor methods), but the native side exposes
    // `__axle_stdlib_<module>_<Class>_new(args)` via `#[axle_native]`.
    // The factory `<lowerFirst(name)>New(args)` carries the signature
    // we need to mirror. `MethodId` for the ctor comes after every
    // regular method so there's no overlap with `method_tables`
    // entries populated by `register_methods` above.
    let ctor_method_idx = method_ids.len() as u32;
    if let Some(ctor_fid) =
        register_synthetic_ctor(ctx, type_id, class_name, &module_path, ctor_method_idx, span)
    {
        method_ids.push(ctor_fid);
    }

    // Back-fill the method list now that every method FunctionId is known.
    // `program.push_type` already consumed the def; rewrite it in place.
    if let Some((_, def)) = ctx.program.types.get_mut(type_id.0 as usize) {
        if let HirTypeDef::Class {
            methods: ref mut slot,
            ..
        } = def
        {
            *slot = method_ids;
        }
    }

    Some(type_id)
}

/// Synthesise a native HirFunction for a stdlib free function
/// imported by name. Returns `true` if a matching function was
/// found in any stdlib module and the HirFunction was registered.
///
/// Unlike class methods, free functions don't take an implicit
/// `self` — the stdlib's `HirFunctionExport.params` is used
/// verbatim as the function's parameter list.
fn synthesize_free_function(ctx: &mut SemaCtx, name: &str, span: Span) -> bool {
    if ctx.naming.functions_by_name.contains_key(name) {
        return true;
    }
    // Walk every module looking for a top-level function with this
    // name. Class-method exports are stored as "Class.method" so
    // won't match a bare name — that's what we want.
    let module_and_export = (|| {
        for m in &ctx.stdlib_meta.modules {
            if let Some(f) = m.hir.functions.iter().find(|f| f.name == name) {
                return Some((m.path.clone(), f.clone()));
            }
        }
        None
    })();
    let Some((module_path, export)) = module_and_export else {
        return false;
    };
    // Skip class methods (shape "Class.method") — those are
    // handled by the class-synthesis path.
    if export.name.contains('.') {
        return false;
    }
    // Reconstruct the mangled FFI symbol that the stdlib bitcode
    // carries. See `rewrite_stdlib_names` in
    // `axle_stdlib/build.rs`.
    let ffi_symbol = axle_common::abi::stdlib_symbol::mangle(&module_path, &export.name);

    let mut params = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
        params.push(HirParameter {
            id: ctx.alloc_param_id(),
            name: format!("arg{}", i),
            ty: lower_type_ref(ctx, p_ty),
            ownership: axle_ast::OwnershipKind::default(),
            span,
        });
    }
    let return_type = lower_type_ref(ctx, &export.return_type);
    let hf = HirFunction {
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body: HirBlock::empty(span),
        throws: Vec::new(),
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
    };
    let fid = ctx.program.push_function(hf);
    // Register under the unmangled name so `foo(...)` in user code
    // resolves. The `ffi_symbol` is what the LLVM decl carries.
    ctx.naming.functions_by_name.insert(name.to_string(), fid);
    ctx.naming.functions_by_name.insert(ffi_symbol, fid);
    ctx.naming.fn_return_types.insert(fid, return_type);
    ctx.reset_function_ids();
    true
}

fn lower_fields(
    ctx: &mut SemaCtx,
    export: &HirClassExport,
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let mut fields = Vec::with_capacity(export.fields.len());
    let mut layout = Vec::with_capacity(export.fields.len());
    for f in &export.fields {
        let ty = lower_type_ref(ctx, &f.ty);
        fields.push(HirField {
            name: f.name.clone(),
            ty: ty.clone(),
            span,
        });
        layout.push(FieldLayoutEntry {
            name: f.name.clone(),
            ty,
            visibility: stdlib_visibility_to_ast(f.visibility),
        });
    }
    (fields, layout)
}

/// Synthesise a constructor for a stdlib handle class that maps
/// directly to `__axle_stdlib_<module>_<Class>_new(args)`.
/// Signature is inferred from the `<lowerFirst(name)>New` factory
/// in the same module when present; zero-arg otherwise.
///
/// Also registers the ctor in `method_tables` under the key
/// `"new"` so codegen's `stdlib_handle_new` can find it via
/// `find_method(class, "new")`.
fn register_synthetic_ctor(
    ctx: &mut SemaCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    method_idx: u32,
    span: Span,
) -> Option<FunctionId> {
    // Factory naming lives in the single-source `stdlib_naming`
    // module so the contract between `axle_stdlib/build.rs` and
    // this synthesiser never drifts. Audit §4.1.
    let factory_name = axle_common::abi::stdlib_naming::factory_name_for(class_name);
    let factory = ctx.stdlib_meta.lookup_function(module_path, &factory_name).cloned();

    let ffi_symbol = axle_common::abi::stdlib_symbol::mangle_method(
        module_path,
        class_name,
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY,
    );
    // Params: mirror the factory's params (skipping any synthesized
    // self) or default to zero args.
    let mut params = Vec::new();
    if let Some(f) = &factory {
        for (i, p_ty) in f.params.iter().enumerate() {
            params.push(HirParameter {
                id: ctx.alloc_param_id(),
                name: format!("arg{}", i),
                ty: lower_type_ref(ctx, p_ty),
                ownership: axle_ast::OwnershipKind::default(),
                span,
            });
        }
    }
    // Return type: the class handle itself, i.e. `User(class_id)`,
    // which lowers to i32 in codegen's type_mapper.
    let return_type = HirType::User(class_id);

    let hf = HirFunction {
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body: HirBlock::empty(span),
        throws: Vec::new(),
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
    };
    let fid = ctx.program.push_function(hf);
    ctx.naming.functions_by_name.insert(ffi_symbol, fid);
    ctx.naming.fn_return_types.insert(fid, return_type);
    ctx.reset_function_ids();

    // Wire into the class's method table under the "new" key.
    // `method_idx` places the ctor after every regular method so it
    // has a distinct `MethodId` if any codepath dispatches via
    // `HirCallTarget::Method { method, .. }` rather than the usual
    // `stdlib_handle_new` shortcut.
    let entry = MethodEntry {
        method: MethodId::new(method_idx),
        function: fid,
    };
    ctx.naming.method_tables.entry(class_id).or_default().insert(
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY.to_string(),
        entry,
    );
    Some(fid)
}

fn register_methods(
    ctx: &mut SemaCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    export: &HirClassExport,
    span: Span,
) -> Vec<FunctionId> {
    let mut method_ids: Vec<FunctionId> = Vec::with_capacity(export.methods.len());
    let mut table: std::collections::HashMap<String, MethodEntry> =
        std::collections::HashMap::new();

    for method_name in &export.methods {
        // Stdlib functions export their class methods as
        // `"ClassName.methodName"` — see `axle_stdlib/build.rs`.
        let qualified = format!("{}.{}", class_name, method_name);
        let Some(export_fn) = ctx.stdlib_meta.lookup_function(module_path, &qualified).cloned()
        else {
            // Reviewer S2-004 / audit §3.8: the loop used to emit a
            // stderr warning before skipping. `eprintln!` bypassed
            // the diagnostic channel, so the warning was invisible
            // to LSP / CI log scrapers. Route through
            // `SemanticError::stdlib_method_missing_metadata`
            // instead — user code never hits this path (stdlib-only
            // callers), and the stdlib build reports all misses as
            // a proper diagnostic list.
            ctx.err(SemanticError::stdlib_method_missing_metadata(
                method_name,
                class_name,
                module_path,
                span,
            ));
            continue;
        };

        let fn_id = synthesise_native_fn(
            ctx,
            class_id,
            module_path,
            class_name,
            method_name,
            &export_fn,
            span,
        );
        let method_idx = method_ids.len();
        method_ids.push(fn_id);
        table.insert(
            method_name.clone(),
            MethodEntry {
                method: MethodId::new(method_idx as u32),
                function: fn_id,
            },
        );
    }
    ctx.naming.method_tables.insert(class_id, table);
    method_ids
}

/// Lower the parameters of a stdlib method export into `HirParameter`s.
///
/// The first slot is always the receiver — the stdlib's precompiled
/// HIR already includes `self` there, so we don't prepend another
/// one or arity checks on the user side would surface as
/// "expected N+1, found N". We override the receiver's type to the
/// plain `User(class_id)` form (bypassing whatever shape the
/// metadata stored — `HeapOwned(User(_))` for regular classes) so
/// the `type_mapper` lowers it to LLVM `i32` for handle-based
/// classes, matching the native FFI's `_method(handle, …)` shape.
///
/// Audit BUG-SEMA-21: the caller owns `class_id` and threads it in
/// as a parameter. The old `types_by_name.get(...).unwrap_or_else(||
/// TypeId::new(0))` sentinel lookup is gone.
///
/// Coherence S3-006 / P-4.2 extracted this out of
/// [`synthesise_native_fn`] so the parent function stays under the
/// 40-line mark.
fn make_native_params(
    ctx: &mut SemaCtx,
    class_id: TypeId,
    export: &HirFunctionExport,
    span: Span,
) -> Vec<HirParameter> {
    let mut params: Vec<HirParameter> = Vec::with_capacity(export.params.len());
    for (i, p_ty) in export.params.iter().enumerate() {
        let (name, ownership, ty) = if i == 0 {
            (
                axle_hir::naming::SELF_PARAM_NAME.to_string(),
                axle_ast::OwnershipKind::Borrowed,
                HirType::User(class_id),
            )
        } else {
            (
                format!("arg{}", i - 1),
                axle_ast::OwnershipKind::default(),
                lower_type_ref(ctx, p_ty),
            )
        };
        params.push(HirParameter {
            id: ctx.alloc_param_id(),
            name,
            ownership,
            ty,
            span,
        });
    }
    params
}

/// Synthesise a native HIR function mirroring a stdlib method.
/// The `name` field carries the FFI-mangled symbol so codegen's
/// `functions::declare_llvm_signature` emits the extern decl the
/// linker pairs with the Rust `#[axle_native]` impl.
fn synthesise_native_fn(
    ctx: &mut SemaCtx,
    class_id: TypeId,
    module_path: &str,
    class_name: &str,
    method_name: &str,
    export: &HirFunctionExport,
    span: Span,
) -> FunctionId {
    // The stdlib's `HirFunctionExport.name` / `ffi_symbol` still
    // carry the unmangled `"Class.method"` form — the mangled LLVM
    // symbol is computed by the stdlib's build script right before
    // emitting bitcode (see `rewrite_stdlib_names` in
    // `axle_stdlib/build.rs`). Recompute it here so the extern
    // decl's name matches the compiled bitcode's symbol.
    // `mangle_method` already consumes `class_name` above — we
    // ignore `export.ffi_symbol` because the stdlib metadata carries
    // the unmangled `"Class.method"` form and we need the mangled
    // LLVM symbol the bitcode actually exports.
    let ffi_symbol =
        axle_common::abi::stdlib_symbol::mangle_method(module_path, class_name, method_name);
    let params = make_native_params(ctx, class_id, export, span);
    let return_type = lower_type_ref(ctx, &export.return_type);

    let body = HirBlock::empty(span);
    let hf = HirFunction {
        id: FunctionId::new(0),
        name: ffi_symbol.clone(),
        params,
        return_type: return_type.clone(),
        body,
        throws: Vec::new(),
        is_async: false,
        is_native: true,
        locals: Vec::new(),
        span,
    };
    let fid = ctx.program.push_function(hf);
    ctx.naming.functions_by_name.insert(ffi_symbol.clone(), fid);
    ctx.naming.fn_return_types.insert(fid, return_type);
    // Reset the param id counter so subsequent real function
    // conversions start at ParamId(0). `alloc_param_id` was only
    // called for the synthesised method above.
    ctx.reset_function_ids();
    fid
}

/// Convert the serialisable `HirTypeRef` shape to a `HirType`.
/// User-named references emit a stderr warning and fall back to
/// `HirType::Error` when the target type hasn't been registered —
/// reviewer S2-001 flagged the old `Unit` fallback as silently
/// producing void-typed params that reach codegen. `HirType::Error`
/// is absorbed by the assignability / `assert_well_formed` gates
/// before emission, so a missing stdlib type dependency surfaces as
/// a compile-time signal instead of an ABI corruption.
fn lower_type_ref(ctx: &SemaCtx, r: &HirTypeRef) -> HirType {
    use HirTypeRef::*;
    match r {
        Void => HirType::Unit,
        Bool => HirType::Bool,
        I8 => HirType::I8,
        I16 => HirType::I16,
        I32 => HirType::I32,
        I64 => HirType::I64,
        F32 => HirType::F32,
        F64 => HirType::F64,
        Char => HirType::Char,
        String => HirType::String,
        User(name) => match ctx.naming.types_by_name.get(name).copied() {
            Some(id) if ctx.naming.class_type_ids.contains(&id) => {
                HirType::HeapOwned(Box::new(HirType::User(id)))
            }
            Some(id) => HirType::User(id),
            None => {
                // Audit §3.8: previously stderr-eprintlnt; now silent
                // because this branch only fires for the stdlib's own
                // bitcode build (user code threads through the normal
                // `resolve_type` which already emits `undefined_type`).
                // An unresolved stdlib user type is a metadata-build
                // problem, not a user-code problem, and surfaces as
                // `HirType::Error` in the consumed signatures.
                HirType::Error
            }
        },
        HeapOwned(inner) => HirType::HeapOwned(Box::new(lower_type_ref(ctx, inner))),
        HeapShared(inner) => HirType::HeapShared(Box::new(lower_type_ref(ctx, inner))),
        ArenaRef(inner) => HirType::ArenaRef(
            Box::new(lower_type_ref(ctx, inner)),
            axle_hir::ArenaId::new(0),
        ),
        Borrow(inner) => HirType::Borrow(Box::new(lower_type_ref(ctx, inner))),
        Nullable(inner) => HirType::Nullable(Box::new(lower_type_ref(ctx, inner))),
        Array { elem, size } => HirType::Array {
            elem: Box::new(lower_type_ref(ctx, elem)),
            size: match size {
                Some(n) => axle_hir::ArraySize::Static(*n),
                None => axle_hir::ArraySize::Dynamic,
            },
        },
        Tuple(parts) => HirType::Tuple(parts.iter().map(|p| lower_type_ref(ctx, p)).collect()),
        Range(inner) => HirType::Range(Box::new(lower_type_ref(ctx, inner))),
        Future(inner) => HirType::Future(Box::new(lower_type_ref(ctx, inner))),
        AsyncFuture(inner) => HirType::AsyncFuture(Box::new(lower_type_ref(ctx, inner))),
    }
}

fn stdlib_visibility_to_ast(v: axle_hir::stdlib_metadata::Visibility) -> axle_ast::Visibility {
    match v {
        axle_hir::stdlib_metadata::Visibility::Public => axle_ast::Visibility::Public,
        axle_hir::stdlib_metadata::Visibility::Protected => axle_ast::Visibility::Protected,
        axle_hir::stdlib_metadata::Visibility::Private => axle_ast::Visibility::Private,
    }
}

