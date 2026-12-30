//! Constructor synthesis helpers for stdlib classes — the four `new`
//! ctor shapes ([`register_synthetic_ctor`] native handle stub,
//! [`register_exception_ctor`] real `self.message = message` body,
//! [`register_external_ctor`] extern bound to the compiled `__ctor`, and
//! [`register_empty_ctor`] the defined no-op for field-less throwables).
//!
//! All four pick up a class's FFI symbols from `StdlibMetadata` and wire
//! the ctor into the `naming.sigs.method_tables` lookup codegen consults
//! at every `new Class(args)` site. The receiver / table-key / argument
//! shape they share lives in [`super::ctor_shape`]; per-method registration
//! in the sibling [`super::register_methods`].

use axle_common::abi::stdlib_naming::{factory_name_for, CTOR_METHOD_KEY};
use axle_common::abi::symbol_dispatch::mangle_method;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::naming::{ctor_of, CTOR_NAME};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::AccessBytes;

use axle_ast::declaration::{OwnershipKind, Visibility};
use axle_hir::program::HirParameter;
use axle_hir_exports::{HirClassExport, HirTypeRef};

use super::ctor_shape::{
    ctor_self_abi, ctor_self_param, ctor_table_key, push_ctor_arg_params, restate_ctor_conventions,
    stamp_ctor_body_keeps,
};
use super::free_function::{build_native_hir_function, with_saved_fn_counters, NativeFnSpec};
use super::type_ref::resolve_throws_names;
use crate::hir_builder::ctx::{LowerCtx, MethodEntry};

/// The class a constructor is registered for, and where in its method table.
#[derive(Clone, Copy)]
pub(super) struct CtorSite<'a> {
    pub(super) class_id: TypeId,
    pub(super) class_name: &'a str,
    /// Position of the constructor in the class's method list.
    pub(super) method_idx: u32,
    pub(super) span: Span,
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
    site: &CtorSite<'_>,
    module_path: &str,
    class_export: &HirClassExport,
) -> Option<FunctionId> {
    let CtorSite {
        class_id,
        class_name,
        method_idx,
        span,
    } = *site;
    let ffi_symbol = mangle_method(module_path, class_name, CTOR_METHOD_KEY);
    let ctor_params_meta = &class_export.ctor_params;

    // The declaration's own error set, carried rather than defaulted to empty: `may_throw`
    // reads it off this function through the ctor index, and an empty set is the claim that
    // `new C(...)` cannot raise. This is empty for every stdlib class, but a fact that is
    // read must be the declared one, not the one the convention predicts.
    let throws = resolve_throws_names(ctx, &class_export.ctor_throws, span);

    // Ctor synthesis runs mid-lowering of a real function (`new
    // HashMap()` inside `main`); `with_saved_fn_counters` guards the
    // caller's `next_local_id` / `next_param_id` so the next `let`
    // can't collide on `LocalId(0)` with an earlier local.
    let fid = with_saved_fn_counters(ctx, |ctx| {
        // The user ctor shape: implicit `self` at index 0 (which
        // `check_ctor_signature` skips), then user args — the class's explicit
        // `Name(args)`, else the `<lowerFirst>New` factory signature.
        let self_id = ctx.alloc_param_id();
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        let factory_params: Vec<HirTypeRef>;
        let param_tys: &[HirTypeRef] = if !ctor_params_meta.is_empty() {
            ctor_params_meta
        } else {
            let factory_name = factory_name_for(class_name);
            match ctx.stdlib_meta.lookup_function(module_path, &factory_name) {
                Some(f) => {
                    factory_params = f.params.clone();
                    &factory_params
                }
                None => &[],
            }
        };
        push_ctor_arg_params(ctx, &mut params, param_tys, span);
        let return_type = HirType::User(class_id);
        let mut hf = build_native_hir_function(NativeFnSpec {
            ffi_symbol: ffi_symbol.clone(),
            params,
            return_type,
            throws,
            span,
        });
        hf.self_abi = ctor_self_abi(ctx, class_id);
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ffi_symbol.clone(), fid);

        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` can validate `new Class(args)` arity.
        ctx.naming.ids.insert_function(ctor_of(class_name), fid);
        fid
    });

    register_ctor_table_entry(ctx, class_id, method_idx, fid);
    Some(fid)
}

/// Synthesise a **real** `(message : string)` constructor for an
/// exception class — body `self.message = message`.
///
/// Exception roots are pure data classes, not FFI handles: there is no
/// native `_new` symbol to call, so a native stub (as
/// [`register_synthetic_ctor`] emits) would leave `super(message)` and
/// `new X(msg)` pointing at an undefined symbol at link time.
///
/// This emits a genuine `HirFunctionKind::Constructor` with a field-store body,
/// so the ctor links and writes the message into the inherited slot. `message`
/// is the only base-exception field — a `code` (or any other channel) is a
/// field the throwing exception declares for itself.
pub(super) fn register_exception_ctor(
    ctx: &mut LowerCtx,
    site: &CtorSite<'_>,
    message_field_index: FieldIndex,
) -> FunctionId {
    let CtorSite {
        class_id,
        class_name,
        method_idx,
        span,
    } = *site;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        let msg_id = ctx.alloc_param_id();
        let self_param = ctor_self_param(ctx, class_id, self_id, span);
        // The `self.message = …` write and the `e.message` GEPs address the
        // receiver as a struct pointer, so an exception ctor exists only for a
        // heap-lowered (non-handle) class.
        let self_ty = self_param.ty.clone();
        let params = vec![
            self_param,
            HirParameter::new(
                msg_id,
                "message".to_string(),
                HirType::String,
                OwnershipKind::default(),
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
            bytes: AccessBytes::default(),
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
            name: ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body,
            span,
            self_abi: ctor_self_abi(ctx, class_id),
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ctor_of(class_name), fid);
        fid
    });
    register_ctor_table_entry(ctx, class_id, method_idx, fid);
    fid
}

/// Register an already-pushed ctor `fid` into the class method table
/// under the canonical `new` key — the slot constructor resolution
/// (`check_ctor_signature_on`) consults.
///
/// Used when the ctor is reconstructed from a generic class's carried body
/// (`generic_template::synthesise_generic_template_fn`) rather than one of the
/// four `register_*_ctor` synthesisers, which wire the table inline.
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
            // A constructor is reached by `new C()`, not through a name the
            // ladder governs.
            visibility: Visibility::Public,
            declared_in: ctx.current_module,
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
///
/// `kind = Constructor` so `TypeIndices` registers it as the class
/// ctor and `lower_alloc` calls it with the
/// struct-pointer `self` prepended (the standard heap-class path).
pub(super) fn register_external_ctor(
    ctx: &mut LowerCtx,
    site: &CtorSite<'_>,
    module_path: &str,
    class_export: &HirClassExport,
) -> FunctionId {
    let CtorSite {
        class_id,
        class_name,
        method_idx,
        span,
    } = *site;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;
    let ffi_symbol = mangle_method(module_path, class_name, CTOR_NAME);

    // The declaration's own error set, resolved from names: a stdlib module is
    // compiled alone, so a cross-module exception is `HirType::Error` in its
    // HIR. Read, not defaulted to empty — `may_throw::compute` reads
    // `HirFunction.throws`, so a constructor reported infallible has its call
    // site compiled with no landing pad and a `throw` in its body lands nowhere.
    let throws = resolve_throws_names(ctx, &class_export.ctor_throws, span);
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();

        // A non-handle class's `HeapOwned(User(_))` self lowers to a struct
        // pointer, matching the ctor compiled into `stdlib.bc`.
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        push_ctor_arg_params(ctx, &mut params, &class_export.ctor_params, span);
        stamp_ctor_body_keeps(&mut params, &class_export.ctor_kept_params);
        restate_ctor_conventions(&mut params, &class_export.ctor_param_ownership);
        let mut hf = HirFunction {
            id: FunctionId::new(0),
            // The canonical `Class::__ctor` name lets `may_throw::compute` find
            // this ctor and read the declaration's own `throws` above, so an
            // infallible constructor taints no `new C()` caller.
            name: ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            throws,
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            is_native: true,
            span,
            self_abi: ctor_self_abi(ctx, class_id),
            ..Default::default()
        };

        // The extern's LLVM symbol is the mangled `__ctor` symbol the
        // ctor body is compiled under in `stdlib.bc` (codegen reads
        // `link_symbol` before `name` — see `functions::declare`).
        hf.link_symbol = Some(ffi_symbol.clone());
        let fid = ctx.program.push_function(hf);

        // Register under the canonical `Class::__ctor` key so
        // `check_ctor_signature` validates `new Class(args)` arity.
        ctx.naming.ids.insert_function(ctor_of(class_name), fid);
        fid
    });
    register_ctor_table_entry(ctx, class_id, method_idx, fid);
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
/// stdlib never compiles (the class declares no ctor).
///
/// This emits a genuine, **defined** `HirFunctionKind::Constructor` with an
/// empty body and the `HeapOwned` pointer self ABI, so `new X(args)` links and
/// the receiver decodes correctly.
pub(super) fn register_empty_ctor(
    ctx: &mut LowerCtx,
    site: &CtorSite<'_>,
    ctor_params_meta: &[HirTypeRef],
) -> FunctionId {
    let CtorSite {
        class_id,
        class_name,
        method_idx,
        span,
    } = *site;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;
    let fid = with_saved_fn_counters(ctx, |ctx| {
        let self_id = ctx.alloc_param_id();
        let mut params = vec![ctor_self_param(ctx, class_id, self_id, span)];
        push_ctor_arg_params(ctx, &mut params, ctor_params_meta, span);
        let hf = HirFunction {
            id: FunctionId::new(0),
            name: ctor_of(class_name),
            kind: HirFunctionKind::Constructor {
                class: class_id,
                self_param: self_id,
            },
            params,
            return_type: HirType::Unit,
            body: HirBlock::empty(span),
            span,
            self_abi: ctor_self_abi(ctx, class_id),
            ..Default::default()
        };
        let fid = ctx.program.push_function(hf);
        ctx.naming.ids.insert_function(ctor_of(class_name), fid);
        fid
    });
    register_ctor_table_entry(ctx, class_id, method_idx, fid);
    fid
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::verdict::{HirFunctionKind, SelfAbiKind};

    use super::*;

    fn object_site(class_id: TypeId) -> CtorSite<'static> {
        CtorSite {
            class_id,
            class_name: "Object",
            method_idx: 0,
            span: Span::dummy(),
        }
    }

    /// A handle class keeps the by-value `User(class)` self — the shape
    /// `read::function::abi_params` strips before the native `_new` LLVM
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
    /// pointer — the shape the allocation's constructor call prepends. A by-value self here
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
        let fid = register_empty_ctor(&mut ctx, &object_site(cid), &[]);
        let f = ctx
            .program
            .functions
            .iter()
            .find(|f| f.id == fid)
            .expect("ctor pushed onto the program");
        assert!(!f.is_native, "empty ctor must be a defined fn, not extern");
        assert!(
            f.link_symbol.is_none(),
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

    /// The stamped ABI and the receiver's type must describe the same
    /// contract: a pointer receiver is passed, a handle ctor's synthetic one is
    /// stripped. Reading them apart is what the field exists to prevent — a
    /// signature whose parameter count disagrees with its call sites fails
    /// verification.
    #[test]
    fn test_ctor_self_abi_matches_the_receiver_shape() {
        let mut ctx = LowerCtx::new();
        let handle = TypeId::new(7);
        ctx.program.add_stdlib_handle_class(handle);
        assert_eq!(
            ctor_self_abi(&ctx, handle),
            SelfAbiKind::SynthesizedNotPassed
        );
        assert_eq!(ctor_self_abi(&ctx, handle).stripped_leading_params(), 1);

        let regular = TypeId::new(8);
        assert_eq!(ctor_self_abi(&ctx, regular), SelfAbiKind::Pointer);
        assert_eq!(ctor_self_abi(&ctx, regular).stripped_leading_params(), 0);
    }

    /// The ctor synthesisers stamp what they decided, so the function carries
    /// its own receiver contract rather than leaving the default `None` — the
    /// shape of a free function, which a constructor with a receiver is not.
    #[test]
    fn test_register_empty_ctor_stamps_the_pointer_receiver() {
        let mut ctx = LowerCtx::new();
        let cid = TypeId::new(7);
        let fid = register_empty_ctor(&mut ctx, &object_site(cid), &[]);
        let f = ctx
            .program
            .functions
            .iter()
            .find(|f| f.id == fid)
            .expect("ctor pushed onto the program");
        assert_eq!(f.self_abi, SelfAbiKind::Pointer);
    }
}
