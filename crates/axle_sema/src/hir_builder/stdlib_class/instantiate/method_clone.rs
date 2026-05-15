//! Per-instantiation method cloning — `ArrayList<i32>.add`'s
//! signature substituted from `T → i32`, FFI symbol mangled
//! through `mangle_generic_method` so codegen reaches the right
//! Rust shim.

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::{HirType, TypeId};

use super::subst::{remap_user_id, substitute};

/// Clone a template method per-instantiation: signature substituted,
/// FFI symbol mangled through `mangle_generic_method`, `kind.class`
/// rebound to the instantiation. Body untouched — native stdlib
/// methods have none; user-defined generic class bodies are Phase 5.
///
/// Returns `None` if the template's FFI symbol can't be parsed
/// (non-stdlib-mangled name); caller drops silently.
pub(super) fn clone_method_for_instance(
    ctx: &mut LowerCtx,
    template_fid: axle_hir::FunctionId,
    template_class_name: &str,
    mono_dims: &[&str],
    resolved_args: &[HirType],
    template_id: TypeId,
    instance_id: TypeId,
) -> Option<axle_hir::FunctionId> {
    use axle_hir::HirFunctionKind;
    let template_fn = ctx.program.functions.get(template_fid.0 as usize)?.clone();
    let (stem, short_method) = parse_stdlib_method_symbol(&template_fn.name, template_class_name)?;
    // `mono_dims` come from `mono_dimension_in`, which only ever
    // yields valid mono dimensions — but a malformed dim degrades to
    // dropping this method rather than aborting the compiler.
    let new_symbol = axle_common::abi::stdlib_symbol::mangle_generic_method(
        &stem,
        template_class_name,
        mono_dims,
        &short_method,
    )
    .ok()?;

    // Rewrite `User(template_id)` → `User(instance_id)` in the
    // signature — the `self` param's type is `User(template_id)`
    // on the template (synthesised stdlib methods are recorded
    // with `kind: Free`, so we can't read it back from the kind;
    // the caller hands us `template_id` explicitly).
    let map_ty = |t: &HirType| -> HirType {
        remap_user_id(&substitute(t, resolved_args), template_id, instance_id)
    };
    let new_params: Vec<axle_hir::HirParameter> = template_fn
        .params
        .iter()
        .map(|p| axle_hir::HirParameter {
            ty: map_ty(&p.ty),
            ..p.clone()
        })
        .collect();
    let new_return = map_ty(&template_fn.return_type);
    let new_throws: Vec<HirType> = template_fn.throws.iter().map(map_ty).collect();

    let new_kind = match template_fn.kind {
        HirFunctionKind::Method { self_param, .. } => HirFunctionKind::Method {
            class: instance_id,
            self_param,
        },
        HirFunctionKind::Constructor { self_param, .. } => HirFunctionKind::Constructor {
            class: instance_id,
            self_param,
        },
        HirFunctionKind::Destructor { self_param, .. } => HirFunctionKind::Destructor {
            class: instance_id,
            self_param,
        },
        HirFunctionKind::Free => HirFunctionKind::Free,
    };

    let mut new_fn = template_fn.clone();
    new_fn.name = new_symbol.clone();
    new_fn.params = new_params;
    new_fn.return_type = new_return;
    new_fn.throws = new_throws;
    new_fn.kind = new_kind;
    let new_fid = ctx.program.push_function(new_fn);

    ctx.naming.ids.insert_function(new_symbol, new_fid);

    Some(new_fid)
}

/// Parse a stdlib-mangled FFI symbol of the form
/// `__axle_stdlib_<stem>_<Class>_<method>` and return `(stem,
/// method)` when `class_name` is present in the position above.
///
/// Symbols that don't follow the shape (free functions, non-stdlib
/// names, classes whose name happens to share a prefix with the
/// stem) return `None` — the caller falls back to defaulting that
/// method on the instantiation.
fn parse_stdlib_method_symbol(symbol: &str, class_name: &str) -> Option<(String, String)> {
    let after_prefix = symbol.strip_prefix(axle_common::abi::stdlib_symbol::PREFIX)?;
    let class_marker = format!("_{}_", class_name);
    let idx = after_prefix.find(&class_marker)?;
    let stem = after_prefix[..idx].to_string();
    let method = after_prefix[idx + class_marker.len()..].to_string();
    Some((stem, method))
}
