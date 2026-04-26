//! Synthesise a native HIR function for a stdlib free function
//! imported by name.
//!
//! Vague 3 of the rearchitecture (`AXLE_REARCHITECTURE.md` §2.7 / F-28)
//! split this out of the former `stdlib_class.rs` monolith — it
//! handles the *imports rewriting* theme, separate from the *class
//! synthesis* logic in [`super`].
//!
//! Unlike class methods, free functions don't take an implicit
//! `self`; the stdlib's `HirFunctionExport.params` is used verbatim
//! as the function's parameter list.

use super::super::ctx::LowerCtx;
use super::lower_type_ref;
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirBlock, HirFunction, HirParameter};

/// Try to register a `HirFunction` for a stdlib free function named
/// `name`. Returns `true` if a matching function existed in any
/// stdlib module (already-registered names also count as a hit, so
/// callers can early-exit).
pub(super) fn synthesize(ctx: &mut LowerCtx, name: &str, span: Span) -> bool {
    if ctx.naming.ids.functions_by_name.contains_key(name) {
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
    // carries. See `rewrite_stdlib_names` in `axle_stdlib/build.rs`.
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
        kind: axle_hir::HirFunctionKind::Free,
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
    ctx.naming
        .ids
        .functions_by_name
        .insert(name.to_string(), fid);
    ctx.naming.ids.functions_by_name.insert(ffi_symbol, fid);
    ctx.naming.sigs.fn_return_types.insert(fid, return_type);
    ctx.reset_function_ids();
    true
}
