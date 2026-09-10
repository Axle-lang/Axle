//! Per-instantiation method cloning.
//!
//! Two flavours, both reached through [`clone_method_for_instance`]:
//!
//! - **Stdlib generic methods** carry the FFI-mangled symbol
//!   `__axle_stdlib_<stem>_<Class>_<method>` and an empty `extern "C"`
//!   body. We re-mangle the symbol through
//!   `mangle_generic_method(stem, Class, mono_dims, method)` so
//!   codegen reaches the right Rust mono shim, and the substituted
//!   signature is enough — there's no body to walk.
//!
//! - **User-defined generic methods** (post-Phase-5) ship a real
//!   HIR body. The symbol is the unmangled HIR name
//!   (`Box::__ctor`, `Box.get`, …); we append the mono-dim suffix
//!   so distinct instantiations don't collide in
//!   `naming.ids.functions_by_name`, then walk the body through
//!   [`super::body_subst::BodySubstituter`] to substitute
//!   `TypeParam(i) → args[i]` and `User(template) → User(instance)`
//!   throughout.

use axle_hir::{HirFunction, HirType, TypeId};

use super::body_subst::BodySubstituter;
use super::subst::{rebind_kind_class, remap_user_id, substitute};
use crate::hir_builder::ctx::LowerCtx;

/// Per-instantiation context shared by every method clone within
/// the same `ClassName<T1, T2, ...>` site. Bundles the five
/// fields that stay invariant across the iteration so
/// [`clone_method_for_instance`] doesn't drag a seven-arg
/// positional call through every map closure.
///
/// Borrowed lifetimes are kept distinct from `ctx`'s `&mut`
/// borrow — the struct holds shared refs into the
/// instantiation-site locals (`name`, `mono_dims`,
/// `resolved_args`) while sema mutates `ctx.program` per clone.
pub(super) struct Instantiation<'a> {
    pub(super) template_class_name: &'a str,
    pub(super) mono_dims: &'a [&'a str],
    pub(super) resolved_args: &'a [HirType],
    pub(super) template_id: TypeId,
    pub(super) instance_id: TypeId,
    /// Template `FunctionId`s of methods reached only via a sibling method
    /// of the same collection (internal helpers like `HashMap.__insertRaw`).
    /// The per-element store-inc is suppressed for these — their store is fed
    /// a moved element, not a fresh co-owner. Computed once per site by
    /// [`super::element_ownership::internal_helper_fids`]; empty for a
    /// non-collection generic class.
    pub(super) internal_helpers: &'a std::collections::HashSet<axle_hir::FunctionId>,
    /// Layout indices of this instantiation's backing `string[]` fields (a
    /// template `T[]` monomorphised to `string[]`). Drives the reclaim +
    /// consume of an owned `string` element store; empty when no argument is
    /// `string`. Computed once per site by
    /// [`super::element_ownership::owned_string_array_fields`].
    pub(super) owned_string_fields: &'a std::collections::HashSet<u32>,
}

/// Clone a template method per-instantiation: signature substituted,
/// FFI symbol regenerated (mangled for stdlib classes, suffix-mono'd
/// for user-defined), `kind.class` rebound to the instantiation, and
/// the body walked with `TypeParam → args[i]` substitution.
pub(super) fn clone_method_for_instance(
    ctx: &mut LowerCtx,
    template_fid: axle_hir::FunctionId,
    inst: &Instantiation<'_>,
) -> Option<axle_hir::FunctionId> {
    let Instantiation {
        template_class_name,
        mono_dims,
        resolved_args,
        template_id,
        instance_id,
        internal_helpers,
        owned_string_fields,
    } = *inst;
    let template_fn = ctx.program.functions.get(template_fid.0 as usize)?.clone();

    // Pick a per-instantiation symbol. Stdlib FFI symbols re-mangle
    // through `mangle_generic_method` so codegen lands on the right
    // Rust shim; user-defined symbols (HIR names like `Box.get` /
    // `Box::__ctor`) substitute the template class name with the
    // instance's pretty name (`Box<i32>`) so `TypeIndices::compute`
    // — which keys on `ctor_of(class.name) = "Box<i32>::__ctor"` —
    // finds the cloned ctor.
    let instance_pretty_name = match ctx.program.types.get(instance_id.0 as usize) {
        Some((_, axle_hir::HirTypeDef::Class { name, .. }))
        | Some((_, axle_hir::HirTypeDef::Struct { name, .. })) => name.clone(),
        _ => format!("{}<{}>", template_class_name, mono_dims.join(",")),
    };
    let new_symbol = if let Some((stem, short_method)) =
        parse_stdlib_method_symbol(&template_fn.name, template_class_name)
    {
        axle_common::abi::stdlib_symbol::mangle_generic_method(
            &stem,
            template_class_name,
            mono_dims,
            &short_method,
        )
        .ok()?
    } else {
        rebrand_user_class_symbol(
            &template_fn.name,
            template_class_name,
            &instance_pretty_name,
        )
    };

    // A regular/heap stdlib class (`HashMap`) carries a *dimensionless*
    // FFI `link_name`, but its body is monomorphised into `stdlib.bc`
    // under the dim'd symbol — re-mangle so the clone links the right
    // one (else instantiations collide on `…__ctor` → LLVM `.1`).
    let new_link_name =
        template_fn.link_name.as_deref().map(|ln| {
            match parse_stdlib_method_symbol(ln, template_class_name) {
                Some((stem, method)) => axle_common::abi::stdlib_symbol::mangle_generic_method(
                    &stem,
                    template_class_name,
                    mono_dims,
                    &method,
                )
                .unwrap_or_else(|_| ln.to_string()),
                None => ln.to_string(),
            }
        });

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

    let new_kind = rebind_kind_class(template_fn.kind, instance_id);

    // Build the instantiated function as a single struct literal
    // so every cloned-from-template field is visible at the call
    // site. The five fields above (`name`, `kind`, `params`,
    // `return_type`, `throws`) are the only signature-shape
    // changes — everything else is intentionally inherited from
    // the template via `..template_fn.clone()`. The
    // body-substitution step below rewrites `body` + `locals` in
    // place; the remaining annotations (`is_async`, `is_native`,
    // `span`, `fp_mode`, `inline_hint`, `link_name`, plus the
    // analysis flags `may_throw` / `uses_arena` / `ctor_inits_all`)
    // do not depend on the type-argument substitution and stay
    // valid for the clone.
    let mut new_fn = HirFunction {
        name: new_symbol.clone(),
        kind: new_kind,
        params: new_params,
        return_type: new_return,
        throws: new_throws,
        link_name: new_link_name,
        ..template_fn.clone()
    };

    // Stdlib `extern "C" fn` bodies are empty, so substitution only runs
    // for user-declared generic class methods carrying a real body.
    if !template_fn.is_native {
        // The per-element store-inc is sound only in a *public mutator*
        // (`ArrayList.add`, `HashMap.put`) — a store fed a fresh
        // user-supplied co-owner. An internal helper (`HashMap.__insertRaw`,
        // reached from `__rehashInto` with a moved element) must not inc, or it
        // double-counts across every rehash. The set is computed structurally
        // from the call graph, never from a collection's name.
        let store_inc_allowed = !internal_helpers.contains(&template_fid);
        substitute_body_types(
            ctx,
            &mut new_fn,
            resolved_args,
            template_id,
            instance_id,
            store_inc_allowed,
            owned_string_fields,
        );
    }

    let new_fid = ctx.program.push_function(new_fn);

    ctx.naming.ids.insert_function(new_symbol, new_fid);

    Some(new_fid)
}

/// Walk the cloned body, substituting `TypeParam(i) → args[i]` and
/// `User(template) → User(instance)` through every `HirExpr` it carries,
/// then advance the node-id counter past the ids the walk consumed.
///
/// `HirVisitMut` reaches the body's expr/stmt tree but not the `HirLocal`
/// annotations on the function struct, so locals' `ty` are rewritten
/// here too. No production reader consults `HirLocal.ty` today, but a
/// stale `TypeParam` / `User(template_id)` there would silently
/// miscompile any future type-driven pass keyed on the declared type.
fn substitute_body_types(
    ctx: &mut LowerCtx,
    new_fn: &mut HirFunction,
    resolved_args: &[HirType],
    template_id: TypeId,
    instance_id: TypeId,
    store_inc_allowed: bool,
    owned_string_fields: &std::collections::HashSet<u32>,
) {
    let failures = ctx.with_node_ids(|ids| {
        // Give the clone its own node-id range before anything reads it.
        //
        // Program-wide node-id uniqueness is what the identity-keyed analyses
        // rest on (`nonneg_values`, `div_guard_safe`, codegen's per-node caches).
        // A cloned body that kept the template's ids collides with the template
        // *and* with every sibling instance — `HashMap<i64, i64>.put` and
        // `HashMap<string, i32>.put` would carry the same ids as each other.
        // The refresh below is what makes that impossible; `range`'s own skip
        // of a `carried_body` rests on the frozen-decision argument stated
        // there, not on this.
        //
        // Nothing is carried over: a clone is a key in none of the id-keyed
        // tables to begin with, and every one of them is rebuilt per compile.
        axle_hir::refresh_block_ids(&mut new_fn.body, ids);
        let mut subst = BodySubstituter {
            args: resolved_args,
            template_id,
            instance_id,
            ids: &mut *ids,
            failures: Vec::new(),
        };
        subst.run(&mut new_fn.body);
        // Param types were already substituted via `map_ty`; their ids carry
        // over from the clone unchanged.
        for l in &mut new_fn.locals {
            l.ty = subst.rewrite_ty(&l.ty);
        }
        // A `match type` that selected an `unsupported` arm or fell through
        // every arm at this instantiation is a sema error, not a codegen leak.
        // Draining here also releases `subst`'s `&mut ids` borrow before the
        // element-ownership passes below mint their own ids.
        let failures = std::mem::take(&mut subst.failures);
        // A carried collection body skipped `refcount_balance` at the stdlib
        // build (element was an abstract `TypeParam`); now that the element
        // type is concrete, insert the `RefcountInc` on each `Shared<U>`
        // element store so the synthesised destructor's per-element
        // `RefcountDec` is balanced. Gated on `carried_body` (a non-carried
        // user generic method runs the real `refcount_balance` and must not
        // be inc'd twice) AND on `store_inc_allowed` (a public mutator, not
        // an internal rehash/grow helper — see
        // `element_ownership::internal_helper_fids`).
        // A source-spelled `releaseSlot` is honoured wherever it is written,
        // including an internal helper: unlike a store, it is the container
        // asking. It runs first, which is what discriminates it from the
        // reclaims inserted below — every `ReclaimSlot` present now came from
        // the source with its disposition undecided, every later one is born
        // resolved.
        if new_fn.carried_body {
            super::element_reclaim::resolve_slot_releases(new_fn, ids, owned_string_fields);
        }
        if new_fn.carried_body && store_inc_allowed {
            super::element_ownership::insert_element_incs(&mut new_fn.body, ids);
            // Sibling of the store-inc: drop the displaced element before each
            // move-in / co-own store (closing the put-overwrite / slot-reuse
            // leak) and mark a moved-in `string` source parameter consumed so
            // a later user read fires E0501. Same gate — never a rehash helper.
            super::element_reclaim::insert_reclaim_and_mark_moves(new_fn, ids, owned_string_fields);
        }
        failures
    });
    // A call to a generic free function made with a `TypeParam` of this
    // class targets an abstract copy codegen skips; the argument types are
    // concrete now, so the call is cut to a concrete copy.
    super::respecialise::run(ctx, &mut new_fn.body, resolved_args);
    super::match_type_fold::emit_match_type_failures(ctx, failures);
}

/// Swap a template class name for an instance pretty-name inside a
/// user-defined method symbol. Handles the two HIR conventions:
///
///   `Box::__ctor` → `Box<i32>::__ctor` (ctors / dtors, `::` separator)
///   `Box.get`    → `Box<i32>.get`     (methods, `.` separator,
///                                       `llvm_name` style)
///
/// Falls back to suffixing the template name with the mono dims when
/// neither separator matches — keeps the clone uniquely named so two
/// instantiations of an exotic HIR shape can still coexist.
fn rebrand_user_class_symbol(template_name: &str, from: &str, to: &str) -> String {
    let from_ctor = format!("{}::", from);
    let from_method = format!("{}.", from);
    if let Some(rest) = template_name.strip_prefix(&from_ctor) {
        return format!("{}::{}", to, rest);
    }
    if let Some(rest) = template_name.strip_prefix(&from_method) {
        return format!("{}.{}", to, rest);
    }
    format!("{}::<{}>", template_name, to)
}

/// Parse a stdlib-mangled FFI symbol of the form
/// `__axle_stdlib_<stem>_<Class>_<method>` and return `(stem,
/// method)` when `class_name` is present in the position above.
///
/// Symbols that don't follow the shape (free functions, non-stdlib
/// names, classes whose name happens to share a prefix with the
/// stem) return `None` — the caller falls back to the user-defined
/// path (HIR-name suffix).
fn parse_stdlib_method_symbol(symbol: &str, class_name: &str) -> Option<(String, String)> {
    let after_prefix = symbol.strip_prefix(axle_common::abi::stdlib_symbol::PREFIX)?;
    let class_marker = format!("_{}_", class_name);
    let idx = after_prefix.find(&class_marker)?;
    let stem = after_prefix[..idx].to_string();
    let method = after_prefix[idx + class_marker.len()..].to_string();
    Some((stem, method))
}
