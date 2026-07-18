//! Constructor synthesis helpers for stdlib classes — the four `new`
//! ctor shapes (`register_synthetic_ctor` native handle stub,
//! `register_exception_ctor` real `self.message = message` body,
//! `register_external_ctor` extern bound to the compiled `__ctor`, and
//! `register_empty_ctor` the defined no-op for field-less throwables).
//! All four pick up a class's FFI symbols from `StdlibMetadata` and wire
//! the ctor into the `naming.sigs.method_tables` lookup codegen consults
//! at every `new Class(args)` site. Per-method registration lives in the
//! sibling [`super::register_methods`].

use super::free_function::{build_native_hir_function, with_saved_fn_counters};
use super::type_ref::lower_type_ref;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirParameter, HirType, MethodId, ParamId, TypeId};

/// The receiver (`self`) parameter for a synthesised stdlib ctor.
///
/// One decision point for every ctor synthesiser so the self ABI can
/// never silently disagree across the three forms. A **handle class**
/// (`i64`-backed, registered in `stdlib_handle_classes`) takes a
/// by-value `User(class)` self — the native `_new(args) -> i64` shim
/// receives no receiver, and `declare::abi_param_slice` strips this
/// exact `User(class)` slot before emitting the LLVM signature. Every
/// other class (exception roots, body-bearing regular heap classes)
/// crosses the receiver as a `HeapOwned<User(class)>` struct pointer —
/// the shape `invoke_ctor` prepends and the compiled `__ctor` body
/// expects. A by-value self on a non-handle class would make codegen
/// decode the passed struct pointer as an inline value and corrupt it.
fn ctor_self_param(ctx: &LowerCtx, class_id: TypeId, self_id: ParamId, span: Span) -> HirParameter {
    let base = if ctx.program.stdlib_handle_classes.contains(&class_id) {
        HirParameter::self_param(class_id, span)
    } else {
        HirParameter::self_ptr(class_id, span)
    };
    HirParameter {
        id: self_id,
        ..base
    }
}

/// The `method_tables` key under which a synthesised ctor is registered.
///
/// One decision point for every ctor synthesiser so the dual-key
/// convention can never silently disagree across the ctor forms. A
/// **handle class** (`i64`-backed) has no mangled `__ctor` — only a
/// native `_new` symbol — so its ctor is keyed under
/// `stdlib_naming::CTOR_METHOD_KEY` (`"new"`), the slot
/// `ctor_check::ctor_user_param_types_on`'s fallback probes. Every
/// other class (exception roots, body-bearing regular heap classes,
/// generic reconstructions) keys under `naming::CTOR_NAME` (`"__ctor"`),
/// the slot `invoke_ctor` / `check_ctor_signature` consult. Deciding by
/// handle-class-ness here mirrors [`ctor_self_param`]: a heap ctor
/// mistakenly keyed under `"new"` (or vice versa) would make
/// `new Class(args)` unresolvable.
fn ctor_table_key(ctx: &LowerCtx, class_id: TypeId) -> &'static str {
    if ctx.program.stdlib_handle_classes.contains(&class_id) {
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY
    } else {
        axle_hir::naming::CTOR_NAME
    }
}

/// Synthesise a constructor for a stdlib handle class that maps
/// directly to `__axle_stdlib_<module>_<Class>_new(args)`.
/// Signature is inferred from the `<lowerFirst(name)>New` factory
/// in the same module when present; zero-arg otherwise.
///
/// Also registers the ctor in `method_tables` under the key
/// `"new"` so codegen's `stdlib_handle_new` can find it via
/// `find_method(class, "new")`.
pub(super) fn register_synthetic_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    method_idx: u32,
    ctor_params_meta: &[axle_hir::stdlib_metadata::HirTypeRef],
    span: Span,
) -> Option<FunctionId> {
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle_method(
        module_path,
        class_name,
        axle_common::abi::stdlib_naming::CTOR_METHOD_KEY,
    );

    // Ctor synthesis runs mid-lowering of a real function (`new
    // HashMap()` inside `main`); `with_saved_fn_counters` guards the
    // caller's `next_local_id` / `next_param_id` so the next `let`
    // can't collide on `LocalId(0)` with an earlier local.
    let fid = with_saved_fn_counters(ctx, |ctx| {
        // Mirrors the user-defined ctor shape: implicit `self` at index 0
        // (required — `check_ctor_signature` does `params.iter().skip(1)`),
        // then user args. Prefer the explicit `constructor(args)` declared
        // on the class; fall back to the `<lowerFirst(name)>New` factory's
        // signature for stdlib classes that still expose only the factory
        // form in their metadata. The self ABI is the one keyed on
        // handle-class-ness (see [`ctor_self_param`]) — bare `User` for the
        // handle classes this synthesiser serves, never an unstripped
        // by-value self on a non-handle struct.
        let self_id = ctx.alloc_param_id();
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        let factory_params: Vec<axle_hir::stdlib_metadata::HirTypeRef>;
        let param_tys: &[axle_hir::stdlib_metadata::HirTypeRef] = if !ctor_params_meta.is_empty() {
            ctor_params_meta
        } else {
            let factory_name = axle_common::abi::stdlib_naming::factory_name_for(class_name);
            match ctx.stdlib_meta.lookup_function(module_path, &factory_name) {
                Some(f) => {
                    factory_params = f.params.clone();
                    &factory_params
                }
                None => &[],
            }
        };
        for (i, p_ty) in param_tys.iter().enumerate() {
            params.push(HirParameter::new(
                ctx.alloc_param_id(),
                axle_hir::naming::synthetic_arg_name(i),
                lower_type_ref(ctx, p_ty, span),
                axle_ast::OwnershipKind::default(),
                span,
            ));
        }
        let return_type = HirType::User(class_id);
        let hf =
            build_native_hir_function(ffi_symbol.clone(), params, return_type, Vec::new(), span);
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ffi_symbol.clone(), fid);
        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` can validate `new Class(args)` arity.
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });

    let entry = MethodEntry {
        method: MethodId::new(method_idx),
        function: fid,
    };
    let ctor_key = ctor_table_key(ctx, class_id).to_string();
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(ctor_key)
        .or_default()
        .push(entry);
    Some(fid)
}

/// Synthesise a **real** `(message : string)` constructor for an
/// exception class — body `self.message = message`.
///
/// Exception roots are pure data classes, not FFI handles: there is no
/// native `_new` symbol to call, so a native stub (as
/// [`register_synthetic_ctor`] emits) would leave `super(message)` and
/// `new X(msg)` pointing at an undefined symbol at link time. This emits
/// a genuine `HirFunctionKind::Constructor` with a field-store body, so
/// the ctor links and writes the message into the inherited slot.
/// `message` is the only base-exception field — a `code` (or any other
/// channel) is a field the throwing exception declares for itself.
pub(super) fn register_exception_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    method_idx: u32,
    message_field_index: u32,
    span: Span,
) -> FunctionId {
    use axle_hir::{
        HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
        HirStmt, HirStmtKind,
    };
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        let msg_id = ctx.alloc_param_id();
        let self_param = ctor_self_param(ctx, class_id, self_id, span);
        // The `self.message = …` field write and the `e.message` GEPs both
        // address the receiver as a struct pointer — so an exception ctor
        // is only ever synthesised for a heap-lowered (non-handle) class
        // and the helper hands back the `HeapOwned` pointer shape.
        let self_ty = self_param.ty.clone();
        let params = vec![
            self_param,
            HirParameter::new(
                msg_id,
                "message".to_string(),
                HirType::String,
                axle_ast::OwnershipKind::default(),
                span,
            ),
        ];
        // `self.message = message` — receiver is `SelfExpr` (not the self
        // param) so the ctor-init analysis and codegen field-write path
        // recognise it like any hand-written ctor body.
        let receiver = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            self_ty,
            HirExprKind::SelfExpr,
        );
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: message_field_index,
            origin: class_id,
        };
        let value = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            HirType::String,
            HirExprKind::Param(msg_id),
        );
        let assign = HirExpr::new(
            ctx.alloc_hir_node_id(),
            span,
            HirType::String,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), span)],
            span,
        );
        let hf = HirFunction {
            id: FunctionId::new(0),
            name: axle_hir::naming::ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body,
            span,
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });
    let ctor_key = ctor_table_key(ctx, class_id).to_string();
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(ctor_key)
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
    fid
}

/// Register an already-pushed ctor `fid` into the class method table
/// under the canonical `new` key — the slot `lower_alloc`'s `invoke_ctor`
/// and `check_ctor_signature` consult. Used when the ctor is
/// reconstructed from a generic class's carried body
/// (`generic_template::synthesise_generic_template_fn`) rather than one of
/// the four `register_*_ctor` synthesisers, which wire the table inline.
pub(super) fn register_ctor_table_entry(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    method_idx: u32,
    fid: FunctionId,
) {
    let ctor_key = ctor_table_key(ctx, class_id).to_string();
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(ctor_key)
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
}

/// Synthesise an **external** constructor for a regular (body-bearing)
/// stdlib class — one whose ctor + method bodies are compiled into
/// `stdlib.bc` (not native Rust, not an `i64` handle).
///
/// Unlike [`register_exception_ctor`] (which synthesises a real
/// `self.message = message` body) and [`register_synthetic_ctor`]
/// (which emits the native `_new` handle stub), this ctor has **no
/// Axle-side body**: its `name` is the FFI-mangled `__ctor` symbol —
/// identical to what `rewrite_stdlib_names` (`axle_stdlib/build.rs`)
/// emits for `Class::__ctor` — and `is_native` makes codegen emit an
/// extern decl that links to the compiled body in `stdlib.bc`.
/// `kind = Constructor` so `TypeIndices` registers it as the class
/// ctor and `lower_alloc`'s `invoke_ctor` calls it with the
/// struct-pointer `self` prepended (the standard heap-class path).
pub(super) fn register_external_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    module_path: &str,
    method_idx: u32,
    ctor_params_meta: &[axle_hir::stdlib_metadata::HirTypeRef],
    span: Span,
) -> FunctionId {
    use axle_hir::{HirBlock, HirFunction, HirFunctionKind};
    let ffi_symbol = axle_common::abi::symbol_dispatch::mangle_method(
        module_path,
        class_name,
        axle_hir::naming::CTOR_NAME,
    );
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        // `HeapOwned(User(_))` self lowers to a struct pointer (the
        // class is not a handle), matching the `self` ABI of the
        // ctor compiled into `stdlib.bc`. The helper enforces the
        // pointer shape for this non-handle class.
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        for (i, p_ty) in ctor_params_meta.iter().enumerate() {
            params.push(HirParameter::new(
                ctx.alloc_param_id(),
                axle_hir::naming::synthetic_arg_name(i),
                lower_type_ref(ctx, p_ty, span),
                axle_ast::OwnershipKind::default(),
                span,
            ));
        }
        let mut hf = HirFunction {
            id: FunctionId::new(0),
            // Keep the canonical `Class::__ctor` name so
            // `may_throw::compute`'s by-name ctor lookup resolves this
            // ctor and reads its real (empty) `throws` — otherwise every
            // `new C()` caller is conservatively tainted as may-throw.
            name: axle_hir::naming::ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            is_native: true,
            span,
            ..Default::default()
        };
        // The extern's LLVM symbol is the mangled `__ctor` symbol the
        // ctor body is compiled under in `stdlib.bc` (codegen reads
        // `link_name` before `name` — see `functions::declare`).
        hf.link_name = Some(ffi_symbol.clone());
        let fid = ctx.program.push_function(hf);
        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` validates `new Class(args)` arity.
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });
    let ctor_key = ctor_table_key(ctx, class_id).to_string();
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(ctor_key)
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
    fid
}

/// Synthesise a real, body-less `(args)` constructor for a heap-lowered
/// (non-handle) class that has **no `message` field and no compiled
/// `__ctor` to bind to** — the field-less throwable roots (`Object`, or
/// a user class `extends Object`).
///
/// Such a class is `is_exception_heap` (it sits in the throwable name
/// list or extends a root) yet has nothing to store and no native `_new`
/// symbol. Routing it through [`register_synthetic_ctor`] would emit a
/// native `_new` stub naming `__axle_stdlib_<module>_<Class>_new`, which
/// no crate defines — a link-time *undefined symbol*. Routing it through
/// [`register_external_ctor`] would bind to a mangled `__ctor` symbol the
/// stdlib never compiles (the class declares no ctor). This emits a
/// genuine, **defined** `HirFunctionKind::Constructor` with an empty body
/// and the `HeapOwned` pointer self ABI, so `new X(args)` links and the
/// receiver decodes correctly.
pub(super) fn register_empty_ctor(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    method_idx: u32,
    ctor_params_meta: &[axle_hir::stdlib_metadata::HirTypeRef],
    span: Span,
) -> FunctionId {
    use axle_hir::{HirBlock, HirFunction, HirFunctionKind};
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        for (i, p_ty) in ctor_params_meta.iter().enumerate() {
            params.push(HirParameter::new(
                ctx.alloc_param_id(),
                axle_hir::naming::synthetic_arg_name(i),
                lower_type_ref(ctx, p_ty, span),
                axle_ast::OwnershipKind::default(),
                span,
            ));
        }
        let hf = HirFunction {
            id: FunctionId::new(0),
            name: axle_hir::naming::ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            span,
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming
            .ids
            .insert_function(axle_hir::naming::ctor_of(class_name), fid);
        fid
    });
    let ctor_key = ctor_table_key(ctx, class_id).to_string();
    ctx.naming
        .sigs
        .method_tables
        .entry(class_id)
        .or_default()
        .entry(ctor_key)
        .or_default()
        .push(MethodEntry {
            method: MethodId::new(method_idx),
            function: fid,
        });
    fid
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::HirFunctionKind;

    /// A handle class keeps the by-value `User(class)` self — the shape
    /// `declare::abi_param_slice` strips before the native `_new` LLVM
    /// signature. Anything else would leave an extra arg on the stub.
    #[test]
    fn test_ctor_self_param_handle_class_is_by_value() {
        let mut ctx = LowerCtx::new();
        let cid = TypeId::new(7);
        ctx.program.add_stdlib_handle_class(cid);
        let p = ctor_self_param(&ctx, cid, ParamId::new(0), Span::dummy());
        assert!(
            matches!(p.ty, HirType::User(t) if t == cid),
            "handle-class self must stay by-value User(class), got {:?}",
            p.ty
        );
    }

    /// A non-handle class crosses the receiver as a `HeapOwned` struct
    /// pointer — the shape `invoke_ctor` prepends. A by-value self here
    /// would make codegen decode the passed pointer as an inline value.
    #[test]
    fn test_ctor_self_param_non_handle_class_is_heap_pointer() {
        let ctx = LowerCtx::new();
        let cid = TypeId::new(7);
        let p = ctor_self_param(&ctx, cid, ParamId::new(0), Span::dummy());
        match p.ty {
            HirType::HeapOwned(inner) => assert!(
                matches!(*inner, HirType::User(t) if t == cid),
                "non-handle self must be HeapOwned(User(class))"
            ),
            other => panic!("non-handle self must be a heap pointer, got {other:?}"),
        }
    }

    /// The field-less-throwable ctor is a *defined* `Constructor` (not a
    /// native `_new` stub), with the heap-pointer self and an empty body —
    /// so `new Object()` links instead of hitting an undefined symbol.
    #[test]
    fn test_register_empty_ctor_is_defined_constructor_with_pointer_self() {
        let mut ctx = LowerCtx::new();
        let cid = TypeId::new(7);
        let fid = register_empty_ctor(&mut ctx, cid, "Object", 0, &[], Span::dummy());
        let f = ctx
            .program
            .functions
            .iter()
            .find(|f| f.id == fid)
            .expect("ctor pushed onto the program");
        assert!(!f.is_native, "empty ctor must be a defined fn, not extern");
        assert!(
            f.link_name.is_none(),
            "no native _new / __ctor symbol bound"
        );
        assert!(matches!(f.kind, HirFunctionKind::Constructor { class, .. } if class == cid));
        assert!(f.body.stmts.is_empty(), "empty body — nothing to store");
        match &f.params.first().expect("self param").ty {
            HirType::HeapOwned(inner) => {
                assert!(matches!(**inner, HirType::User(t) if t == cid))
            }
            other => panic!("self must be HeapOwned(User(class)), got {other:?}"),
        }
    }
}
