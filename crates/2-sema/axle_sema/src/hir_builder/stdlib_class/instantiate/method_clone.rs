//! Per-instantiation method cloning, reached through
//! [`clone_method_for_instance`].
//!
//! Two flavours. **Stdlib generic methods** carry an FFI-mangled symbol and an
//! empty `extern "C"` body, so only the symbol is re-mangled — the substituted
//! signature is enough, there is no body to walk. **User-defined generic
//! methods** ship a real HIR body: the symbol gets a mono-dim suffix so distinct
//! instantiations do not collide in `naming.ids.functions_by_name`, then the body
//! is walked through [`super::body_subst::BodySubstituter`], substituting
//! `TypeParam(i) → args[i]` and `User(template) → User(instance)`, and
//! rebinding the template's abstract instances ([`super::rebinding`]).

use std::collections::HashSet;
use std::mem;

use axle_common::abi::stdlib_symbol;
use axle_hir::{HirFunction, HirType, HirTypeDef, TypeId};

use super::body_subst::BodySubstituter;
use super::rebinding::Rebinding;
use super::subst::{rebind_kind_class, remap_user_id, substitute};
use super::{element_ownership, element_reclaim, match_type_fold, respecialise};
use crate::hir_builder::ctx::LowerCtx;

/// Per-instantiation context shared by every method clone within the same
/// `ClassName<T1, T2, ...>` site; bundles the fields invariant across the
/// iteration so [`clone_method_for_instance`] avoids a long positional call.
///
/// The shared refs reach into the instantiation-site locals while sema mutates
/// `ctx.program` per clone, so their lifetimes stay distinct from `ctx`'s `&mut`
/// borrow.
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
    pub(super) internal_helpers: &'a HashSet<axle_hir::FunctionId>,
    /// Layout indices of this instantiation's backing `string[]` fields (a
    /// template `T[]` monomorphised to `string[]`). Drives the reclaim +
    /// consume of an owned `string` element store; empty when no argument is
    /// `string`. Computed once per site by
    /// [`super::element_ownership::owned_string_array_fields`].
    pub(super) owned_string_fields: &'a HashSet<u32>,
    /// What the template's abstract instances resolve to under `resolved_args`.
    pub(super) rebinding: &'a Rebinding,
    /// `true` when `resolved_args` still name a type parameter, so the clone
    /// is itself a template-shaped body: nothing is emitted from it, and the
    /// element-ownership rewrites a concrete element type calls for do not
    /// apply.
    pub(super) abstract_args: bool,
}

/// Clone `template_fid` for `inst`: substituted signature, FFI symbol regenerated,
/// `kind.class` rebound to the instantiation, body walked through
/// [`substitute_body_types`]. `None` when `template_fid` is absent from the
/// program.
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
        rebinding,
        abstract_args,
        ..
    } = *inst;
    let template_fn = ctx.program.functions.get(template_fid.0 as usize)?.clone();

    // Pick a per-instantiation symbol: a stdlib FFI symbol re-mangles through
    // `mangle_generic_method` so codegen lands on the right Rust shim, a
    // user-defined one substitutes the template class name with the instance's
    // pretty name so `TypeIndices::compute` finds the cloned ctor.
    let instance_pretty_name = match ctx.program.types.get(instance_id.0 as usize) {
        Some((_, HirTypeDef::Class { name, .. })) | Some((_, HirTypeDef::Struct { name, .. })) => {
            name.clone()
        }
        _ => format!("{}<{}>", template_class_name, mono_dims.join(",")),
    };
    let new_symbol = if let Some((stem, short_method)) =
        parse_stdlib_method_symbol(&template_fn.name, template_class_name)
    {
        stdlib_symbol::mangle_generic_method(&stem, template_class_name, mono_dims, &short_method)
            .ok()?
    } else {
        rebrand_user_class_symbol(
            &template_fn.name,
            template_class_name,
            &instance_pretty_name,
        )
    };

    // A regular/heap stdlib class (`HashMap`) carries a *dimensionless*
    // FFI `link_symbol`, but its body is monomorphised into `stdlib.bc`
    // under the dim'd symbol — re-mangle so the clone links the right
    // one (else instantiations collide on `…__ctor` → LLVM `.1`).
    let new_link_symbol = template_fn.link_symbol.as_deref().map(|ln| {
        match parse_stdlib_method_symbol(ln, template_class_name) {
            Some((stem, method)) => {
                stdlib_symbol::mangle_generic_method(&stem, template_class_name, mono_dims, &method)
                    .unwrap_or_else(|_| ln.to_string())
            }
            None => ln.to_string(),
        }
    });

    // Rewrite `User(template_id)` → `User(instance_id)` in the signature — the `self` param's
    // type is `User(template_id)` on the template (synthesised stdlib methods are recorded with
    // `kind: Free`, so we can't read it back from the kind; the caller hands us `template_id`
    // explicitly).
    let map_ty = |t: &HirType| -> HirType {
        rebinding.ty(&remap_user_id(
            &substitute(t, resolved_args),
            template_id,
            instance_id,
        ))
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

    // Only the signature shape changes; every other field is inherited from the template via
    // `..template_fn.clone()`. The annotations that do not depend on the type-argument
    // substitution (`span`, `fp_mode`, `inline_hint`, the analysis flags `may_throw` /
    // `uses_arena` / `ctor_inits_all`, …) stay valid for the clone; `body` + `locals` are rewritten below.
    let mut new_fn = HirFunction {
        name: new_symbol.clone(),
        kind: new_kind,
        params: new_params,
        return_type: new_return,
        throws: new_throws,
        link_symbol: new_link_symbol,
        ..template_fn.clone()
    };

    // Stdlib `extern "C" fn` bodies are empty, so substitution only runs
    // for user-declared generic class methods carrying a real body.
    if !template_fn.is_native {
        // The store-inc is sound only in a *public mutator* (`ArrayList.add`
        // fed a fresh co-owner); an internal helper reached from `__rehashInto`
        // with a moved element must not inc or it double-counts. Computed from
        // the call graph, never a collection's name.
        let store_inc_allowed = !internal_helpers.contains(&template_fid);
        substitute_body_types(ctx, &mut new_fn, inst, store_inc_allowed);
    }

    let new_fid = ctx.program.push_function(new_fn);

    // An abstract instance's native shim would take the name of the concrete
    // instance's, so it is left unregistered; nothing resolves a function of
    // an abstract instance by name.
    if !(abstract_args && template_fn.is_native) {
        ctx.naming.ids.insert_function(new_symbol, new_fid);
    }

    Some(new_fid)
}

/// Walk the cloned body, substituting `TypeParam(i) → args[i]` and
/// `User(template) → User(instance)` through every `HirExpr` it carries — and
/// rebinding each abstract instance the template names (`Wrapper<T>` inside
/// `Box<T>`) to its concrete counterpart, class and function ids alike — then
/// advance the node-id counter past the ids the walk consumed.
///
/// The clone gets a fresh node-id range before anything reads it: the
/// identity-keyed analyses (`nonneg_values`, codegen's per-node caches) rest on
/// program-wide node-id uniqueness, and a body that kept the template's ids
/// would collide with the template *and* every sibling instance
/// (`HashMap<i64,i64>.put` sharing ids with `HashMap<string,i32>.put`).
/// Nothing is carried over — a clone is a key in none of the id-keyed tables,
/// and each is rebuilt per compile.
///
/// A *carried* collection body also balances its element store here: it
/// skipped `refcount_balance` at the stdlib build (element was an abstract
/// `TypeParam`), so with the element concrete the synthesised destructor's
/// per-element `RefcountDec` needs a matching `RefcountInc` — gated on
/// `store_inc_allowed`, a public mutator and never an internal rehash helper
/// (`element_ownership::internal_helper_fids`).
///
/// `HirVisitMut` reaches the body's expr/stmt tree but not the `HirLocal`
/// annotations on the function struct, so locals' `ty` are rewritten here too.
/// No production reader consults `HirLocal.ty`, but a stale `TypeParam` /
/// `User(template_id)` there would silently miscompile a type-driven pass keyed
/// on the declared type.
fn substitute_body_types(
    ctx: &mut LowerCtx,
    new_fn: &mut HirFunction,
    inst: &Instantiation<'_>,
    store_inc_allowed: bool,
) {
    let Instantiation {
        resolved_args,
        template_id,
        instance_id,
        owned_string_fields,
        rebinding,
        abstract_args,
        ..
    } = *inst;
    // Which of this instance's own element classes owe a teardown. Asked here,
    // once, because `class_needs_teardown` reads the program and the closure
    // below holds it mutably; the answer is per-instantiation, and a class that
    // owns a heap field answers before its destructor is synthesised.
    let needs_teardown: HashSet<TypeId> = resolved_args
        .iter()
        .filter_map(|a| a.peel_class_id())
        .filter(|c| !abstract_args && super::bounds::class_needs_teardown(ctx, *c))
        .collect();
    // A trait-typed element is one owned object too: its slot is acquired by a
    // move and released by the trait's tag dispatch, exactly as a concrete
    // class's is by its destructor.
    let trait_ids: HashSet<TypeId> = ctx
        .program
        .types
        .iter()
        .filter(|(_, def)| matches!(def, axle_hir::HirTypeDef::Trait { .. }))
        .map(|(id, _)| *id)
        .collect();
    // The element-ownership rewrites answer for a concrete element; an
    // abstract instance has none, and its body is never emitted.
    let rewrites_elements = new_fn.carried_body && !abstract_args;
    let failures = ctx.with_node_ids(|ids| {
        // Fresh node-id range first; the doc above says why uniqueness matters.
        axle_hir::refresh_block_ids(&mut new_fn.body, ids);
        let mut subst = BodySubstituter {
            args: resolved_args,
            template_id,
            instance_id,
            rebinding,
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
        let failures = mem::take(&mut subst.failures);
        // A source-spelled `releaseSlot` runs first: it is the container
        // asking, present with its disposition undecided, whereas the reclaim
        // inserted below is born resolved by the compiler.
        if rewrites_elements {
            // The return half of the refcount pairing, which the stdlib build
            // concluded on an abstract element and so never wrote. Ungated by
            // the store gate below: a helper that returns a stored element
            // hands a reference out like any other reader.
            element_ownership::insert_return_incs(new_fn, ids);
            element_reclaim::resolve_slot_releases(
                new_fn,
                ids,
                owned_string_fields,
                &needs_teardown,
                &trait_ids,
            );
        }
        if rewrites_elements && store_inc_allowed {
            element_ownership::insert_element_incs(&mut new_fn.body, ids);
            // Sibling of the store-inc: drop the displaced element before each
            // move-in / co-own store (closing the put-overwrite / slot-reuse
            // leak) and mark a moved-in `string` source parameter consumed so
            // a later user read fires E0501. Same gate — never a rehash helper.
            element_reclaim::insert_reclaim_and_mark_moves(
                new_fn,
                ids,
                owned_string_fields,
                &needs_teardown,
                &trait_ids,
            );
        }
        failures
    });
    // A call to a generic free function made with a `TypeParam` of this
    // class targets an abstract copy codegen skips; the argument types are
    // concrete now, so the call is cut to a concrete copy.
    respecialise::run(ctx, &mut new_fn.body, resolved_args);
    match_type_fold::emit_match_type_failures(ctx, failures);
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
    let after_prefix = symbol.strip_prefix(stdlib_symbol::PREFIX)?;
    let class_marker = format!("_{}_", class_name);
    let idx = after_prefix.find(&class_marker)?;
    let stem = after_prefix[..idx].to_string();
    let method = after_prefix[idx + class_marker.len()..].to_string();
    Some((stem, method))
}
