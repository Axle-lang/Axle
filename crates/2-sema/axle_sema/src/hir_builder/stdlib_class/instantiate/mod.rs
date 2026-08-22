//! Generic-class instantiation: `ArrayList<i32>` → fresh
//! substituted `HirTypeDef::Class`, cached on
//! `LowerCtx::generic_instances` keyed by `(template_id, concrete-arg
//! identity)` — **full monomorphisation**: `ArrayList<File>` and
//! `ArrayList<Socket>` are two distinct instances, each with its own
//! exact `type_args`.
//!
//! - Fields: cloned with `TypeParam(i) → type_args[i]`.
//! - Methods: cloned per-instantiation with FFI symbols mangled
//!   through `mangle_generic_method` and signatures substituted.
//! - Method tables: rebuilt from the cloned methods so dispatch
//!   never falls back to the template (which still carries
//!   TypeParam in its signatures).
//! - Inheritance hooks: `stdlib_handle_classes` /
//!   `class_type_ids` inherited from the template.
//!
//! `try_instantiate` returns `Some(HirType::Error)` on type
//! errors (arity mismatch, non-generic class with args, arg with
//! no flat ABI representation) and `None` when the name isn't a
//! generic class (caller falls back to the standard resolver).
//!
//! ## Instances are per concrete type; the FFI dimension is per shim
//!
//! Cache identity keys on the concrete arguments ([`instantiation_key`]),
//! so `ArrayList<File>` ≠ `ArrayList<Socket>` and each keeps its real
//! `type_args` (the frozen-return hole closes). FFI mangling still
//! collapses each arg to its mono dimension ([`mono_dimension_in`]) — both
//! link the same `_i64` shim, since `File`/`Socket` are one 64-bit handle.
//!
//! Split into per-concern submodules:
//! * [`subst`]        — `substitute`, `remap_user_id`,
//!                      `contains_type_param`.
//! * [`method_clone`] — `clone_method_for_instance` +
//!                      `parse_stdlib_method_symbol`.

mod args;
mod body_subst;
mod bounds;
mod element_ownership;
mod element_reclaim;
mod free_fn;
mod fuse_entries;
mod match_type_fold;
mod method_clone;
mod mint;
mod queries;
mod subst;
mod table_rebuild;
mod when_materialise;

pub(in crate::hir_builder) use free_fn::monomorphise_call as monomorphise_free_fn_call;

use mint::TemplateShape;
pub(crate) use queries::method_substitution;
pub(crate) use queries::type_name;
use queries::wrap_class_or_handle;
pub(crate) use subst::{contains_type_param, map_user_ids, rebind_kind_class, substitute};

use super::synthesize;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_ast::AxleType;
use axle_common::limits::MAX_INSTANTIATE_DEPTH;
use axle_diagnostics::Span;
use axle_hir::{HirField, HirType, HirTypeDef, TypeId};

use method_clone::clone_method_for_instance;

/// Identity key for a concrete type-argument list — keys the
/// instantiation cache.
///
/// `HirType` is `PartialEq` but deliberately not `Eq`/`Hash` (it carries
/// `Vec<HirType>` payloads with embedded floats), so a `Vec<HirType>`
/// cannot key a `HashMap` directly; its derived `Debug` is the canonical
/// structural rendering used as the key instead. `Debug` prints the
/// interned `TypeId`, so `ArrayList<File>` ≠ `ArrayList<Socket>` even
/// though both share the `i64` FFI dimension. Internal key only, never
/// user-facing.
///
/// The cache correctness depends on `Debug` being **structurally
/// injective** — distinct argument lists must render distinct strings,
/// identical lists identical strings. That dependency is locked by
/// `test_instantiation_key_*` below: a change to the `HirType` `Debug`
/// derive that broke it (collision → wrong shared `type_args`;
/// over-distinction → duplicate re-instantiation) fails those tests
/// rather than silently miscompiling.
fn instantiation_key(args: &[HirType]) -> String {
    format!("{args:?}")
}
/// Reduce the `HirType` returned by [`try_instantiate`] to the bare
/// instantiation `TypeId`, so an allocation site can build its own
/// outer wrapper (`HeapOwned` / `HeapShared` / `ArenaRef`) over the
/// class id.
///
/// `try_instantiate` wraps user-class instantiations in `HeapOwned`
/// (matching the reference shape a non-generic `let x : Bag` gets);
/// the bare `User(id)` form is also produced for handle classes.
/// Centralising the unpack here keeps the allocation site from
/// re-implementing the same `HirType → TypeId` reduction — the only
/// place that must change should the wrap shape evolve (e.g. a future
/// `new shared Box<T>()` returning `HeapShared`).
pub(in crate::hir_builder) fn instantiated_type_id(t: &HirType) -> Option<TypeId> {
    match t {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) => match inner.as_ref() {
            HirType::User(id) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Try to instantiate a generic class. Returns:
///
/// - `Some(HirType::User(instantiation_id))` on success — the
///   substituted instantiation is registered (or retrieved from
///   cache).
/// - `Some(HirType::Error)` on instantiation error (already
///   reported through `ctx.errors`).
/// - `None` when the name does NOT refer to a known generic class
///   — caller should fall back to the standard resolver.
pub(in crate::hir_builder) fn try_instantiate(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    // RAII bump of `instantiate_depth`: the decrement runs on every exit
    // path — an early `return`, a `?` short-circuit inside
    // `try_instantiate_inner`, or a panic — so a leak can never persist
    // for the rest of the compilation. The counter lives on `LowerCtx`
    // (per-program, never otherwise reset), so a missed decrement would
    // hit the cap prematurely and reject legitimate later instantiations
    // with a spurious "generic too deep".
    let depth = DepthGuard::enter(ctx);
    if depth.ctx.instantiate_depth > MAX_INSTANTIATE_DEPTH {
        depth
            .ctx
            .errors
            .push(SemanticError::generic_instantiation_too_deep(
                name,
                MAX_INSTANTIATE_DEPTH,
                span,
            ));
        return Some(HirType::Error);
    }
    try_instantiate_inner(depth.ctx, name, generic_args, span)
}

/// RAII guard that bumps [`LowerCtx::instantiate_depth`] on construction
/// and decrements it on `Drop`, so the recursion-depth counter stays
/// balanced on every exit path of [`try_instantiate`] instead of relying
/// on a hand-matched decrement before each `return`.
struct DepthGuard<'a> {
    ctx: &'a mut LowerCtx,
}

impl<'a> DepthGuard<'a> {
    fn enter(ctx: &'a mut LowerCtx) -> Self {
        ctx.instantiate_depth += 1;
        Self { ctx }
    }
}

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.ctx.instantiate_depth -= 1;
    }
}

fn try_instantiate_inner(
    ctx: &mut LowerCtx,
    name: &str,
    generic_args: &[AxleType],
    span: Span,
) -> Option<HirType> {
    // Lazy-synthesise stdlib classes on first reference. Non-prelude
    // library classes require an explicit `use`; synthesise anyway so
    // downstream errors don't cascade past the actionable diagnostic.
    let template_id = ctx.naming.ids.lookup_type(name).or_else(|| {
        if let Some((module_path, _)) = ctx.stdlib_meta.find_class_any_module(name) {
            if !ctx.stdlib_meta.is_prelude_auto_visible(name) && !ctx.is_stdlib_module {
                let module_path = module_path.to_owned();
                ctx.errors
                    .push(crate::error::SemanticError::stdlib_type_needs_use(
                        name,
                        &module_path,
                        span,
                    ));
            }
            synthesize(ctx, name, span)
        } else {
            None
        }
    })?;
    // One snapshot of the template's class def covers every fetch
    // below. Bounds-checked: `naming.ids` may have a pre-pass entry
    // whose `program.types` slot isn't filled yet — bail rather
    // than panic.
    let template_def = ctx
        .program
        .types
        .get(template_id.0 as usize)
        .map(|(_, def)| def.clone())?;
    let (shape, template_params, template_fields, template_methods) = match template_def {
        HirTypeDef::Class {
            type_params,
            fields,
            methods,
            base,
            traits,
            ..
        } if !type_params.is_empty() => (
            TemplateShape::Class { base, traits },
            type_params,
            fields,
            methods,
        ),
        // A generic **struct** shares every step of this path except the mint:
        // it is a value type, so it has no base, no vtable and no RTTI header,
        // and each instantiation is its own LLVM layout. That is what lets one
        // be an array element with the instantiation's own stride.
        HirTypeDef::Struct {
            type_params,
            fields,
            methods,
            implements,
            ..
        } if !type_params.is_empty() => (
            TemplateShape::Struct { implements },
            type_params,
            fields,
            methods,
        ),
        HirTypeDef::Class { type_params, .. } | HirTypeDef::Struct { type_params, .. }
            if type_params.is_empty() =>
        {
            ctx.errors
                .push(SemanticError::non_generic_class_with_type_args(name, span));
            return Some(HirType::Error);
        }
        // Neither a class nor a struct — let the standard resolver handle
        // it (e.g. `Task<T>` is a builtin wrapper).
        _ => return None,
    };

    if generic_args.len() != template_params.len() {
        ctx.errors.push(SemanticError::generic_arity_mismatch(
            name,
            template_params.len(),
            generic_args.len(),
            span,
        ));
        return Some(HirType::Error);
    }

    let (resolved_args, mono_dims) = match args::resolve(
        ctx,
        args::Request {
            name,
            template_id,
            shape: &shape,
            generic_args,
            span,
        },
    ) {
        args::Resolution::Ready {
            resolved_args,
            mono_dims,
        } => (resolved_args, mono_dims),
        args::Resolution::Answered(ty) => return Some(ty),
    };

    // the frozen-return hole — see the module doc).
    let cache_key = (template_id, instantiation_key(&resolved_args));
    if let Some(&existing) = ctx.generic_instances.get(&cache_key) {
        return Some(wrap_class_or_handle(ctx, existing));
    }

    let substituted_fields: Vec<HirField> = template_fields
        .iter()
        .map(|f| HirField {
            name: f.name.clone(),
            ty: substitute(&f.ty, &resolved_args),
            span: f.span,
            // Monomorphisation preserves the template field's declared
            // visibility — `ArrayList<File>.cap` is as private as
            // `ArrayList<T>.cap`.
            visibility: f.visibility,
        })
        .collect();

    // Name by the concrete arguments (`ArrayList<File>`), not the FFI
    // dimension (`ArrayList<i64>`) — distinct instances must read
    // distinctly in diagnostics and `--emit=hir`.
    let arg_names: Vec<String> = resolved_args.iter().map(|a| ctx.pretty_type(a)).collect();
    let pretty_name = format!("{}<{}>", name, arg_names.join(", "));

    let origin = queries::template_origin(ctx, template_id);
    // Push first with empty `methods` — the per-method clones need
    // `instance_id` for their `HirFunctionKind::Method.class` field.
    // Fuse the two parallel type-parameter arrays into one array of pairs when
    // both elements are scalars: three arrays cost a third cache line on every
    // lookup that hits, and there is nothing to halve when the key is already
    // 8 bytes. Declines — leaving struct-of-arrays — on any shape it does not
    // recognise.
    let fusion = fuse_entries::plan(
        ctx,
        &template_fields,
        &substituted_fields,
        &template_methods,
        &pretty_name,
        span,
    );
    let mint_fields = match &fusion {
        Some(plan) => plan.fields.clone(),
        None => substituted_fields,
    };
    let instance_id = mint::instance(
        ctx,
        mint::MintPlan {
            shape,
            pretty_name,
            substituted_fields: mint_fields,
            resolved_args: &resolved_args,
            template_id,
            origin,
            span,
        },
    );

    // Clone methods per-instantiation with substituted sigs + mangled
    // FFI symbols. Keep a `template_fid → instance_fid` map for the
    // dispatch-table rebuild below: re-parsing the mangled name would
    // mis-split `…_ArrayList_i32_add` and assign the method to the
    // key "i32_add" instead of "add".
    // Structural call-graph signal (no name match): which template methods are
    // reached only via a sibling method of this collection — their per-element
    // store-inc is suppressed (they move, not co-own). Computed once per site.
    let internal_helpers =
        element_ownership::internal_helper_fids(ctx, template_id, &template_methods);
    // Layout indices of the backing `string[]` fields (a template `T[]`
    // monomorphised to `string[]`). Computed once: threaded into the method
    // clones (reclaim + consume of an owned string element store) and reused
    // below to stamp the instance's element-owning teardown.
    let owned_string_fields: std::collections::HashSet<u32> =
        element_ownership::owned_string_array_fields(&template_fields, &resolved_args)
            .into_iter()
            .collect();
    let inst = method_clone::Instantiation {
        template_class_name: name,
        mono_dims: &mono_dims,
        resolved_args: &resolved_args,
        template_id,
        instance_id,
        internal_helpers: &internal_helpers,
        owned_string_fields: &owned_string_fields,
    };
    let mut fid_map: std::collections::HashMap<axle_hir::FunctionId, axle_hir::FunctionId> =
        std::collections::HashMap::new();
    // Clone each template method into the instance. A `filter_map` would
    // silently drop a method whose clone fails, compacting the Vec and
    // shifting every later `MethodId` slot — mis-dispatch/ABI corruption. A
    // clone `None` is always a genuine drift (an invalid template fid or a
    // mangling failure), never a legitimate skip, so fail loudly and abort
    // the instantiation instead.
    let mut instance_methods: Vec<axle_hir::FunctionId> =
        Vec::with_capacity(template_methods.len());
    for &fid in &template_methods {
        let Some(new_fid) = clone_method_for_instance(ctx, fid, &inst) else {
            ctx.errors
                .push(SemanticError::generic_method_clone_failed(name, span));
            return Some(HirType::Error);
        };
        fid_map.insert(fid, new_fid);
        instance_methods.push(new_fid);
    }
    // Rewrite before the ids are handed to the instance's method slot: the
    // rewrite reads them, and moving them first would leave nothing to read.
    match &fusion {
        // The bodies still address the pair; move them onto the fused field. A
        // failure here is an inconsistency with the pre-mint check, never a
        // legitimate skip, so it fails the instantiation rather than emitting a
        // body that names a field the instance no longer has.
        Some(plan) => {
            if !fuse_entries::rewrite(ctx, plan, &instance_methods) {
                ctx.errors
                    .push(SemanticError::generic_method_clone_failed(name, span));
                return Some(HirType::Error);
            }
            fuse_entries::install_field_layout(ctx, instance_id, plan);
        }
        None => table_rebuild::clone_field_layout(ctx, template_id, instance_id, &resolved_args),
    }
    match ctx.program.types_def_mut(instance_id) {
        Some(HirTypeDef::Class { methods: slot, .. })
        | Some(HirTypeDef::Struct { methods: slot, .. }) => *slot = instance_methods,
        _ => {}
    }

    // Stamp each backing `string[]` field (template `T[]` monomorphised to
    // `string[]`) as element-owning, so this instance's synthesised
    // destructor frees each live slot via `FreeString`. Sibling of the
    // element-store-inc pass; read by `synth_dtor`.
    for &idx in &owned_string_fields {
        ctx.program
            .owned_string_array_fields
            .insert((instance_id, idx));
    }

    // Inherit handle/class-type registrations from the template.
    if ctx.program.stdlib_handle_classes.contains(&template_id) {
        ctx.program.add_stdlib_handle_class(instance_id);
    }
    if ctx.naming.sigs.class_type_ids.contains(&template_id) {
        ctx.naming.sigs.class_type_ids.insert(instance_id);
    }

    table_rebuild::rebuild_method_table(ctx, template_id, instance_id, &fid_map);

    // Materialise each `when T : Bound` gated method whose bound is satisfied
    // by this instantiation's concrete arguments — added to the instance's
    // method table so a normal call resolves it (§5.11.1). A non-satisfying
    // group is left out, so its call stays an ordinary `E0015`.
    when_materialise::materialise(ctx, &inst);

    ctx.generic_instances.insert(cache_key, instance_id);
    // Register the instance under its own pretty name (`Pair<i64, i64>`), so a
    // *nested* occurrence resolves by name. `resolve_type`'s pre-pass rewrites
    // `Pair<i64, i64>[]` into an array of that name once the instance exists;
    // without the entry the element would fall back to the template and keep
    // its `TypeParam` fields. The name cannot collide with a source identifier
    // — it carries `<`, `>` and a space — and the pretty name is already
    // load-bearing elsewhere (the ctor key `Box<i32>::__ctor`).
    if let Some(pretty) = queries::type_name(ctx, instance_id) {
        // A stdlib template is synthesised *into* this unit on `use`, so its id
        // sits in the local name table exactly like a user declaration —
        // `stdlib_classes` is what tells them apart, and the answer decides
        // whether the instantiation's `private` fields are reachable.
        let locality = mint::locality(ctx, template_id);
        ctx.naming
            .ids
            .insert_instance_type_name(pretty, instance_id, locality);
    }
    Some(wrap_class_or_handle(ctx, instance_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(n: u32) -> TypeId {
        TypeId::new(n)
    }

    #[test]
    fn test_instantiation_key_distinct_class_args_differ() {
        // The cache identity must distinguish `Foo<File>` from `Foo<Socket>`
        // even though both share the `i64` FFI dimension — otherwise the two
        // instances would collide and share one `type_args` (the frozen-return
        // hole). Locks the `Debug`-injectivity dependency of `instantiation_key`.
        let file = [HirType::User(tid(5))];
        let socket = [HirType::User(tid(6))];
        assert_ne!(instantiation_key(&file), instantiation_key(&socket));
    }

    #[test]
    fn test_instantiation_key_identical_args_match() {
        // Structurally equal argument lists must produce the same key, or the
        // same `Foo<i32>` site would re-instantiate on every reference.
        let a = [HirType::I32, HirType::User(tid(5))];
        let b = [HirType::I32, HirType::User(tid(5))];
        assert_eq!(instantiation_key(&a), instantiation_key(&b));
    }

    #[test]
    fn test_mono_dimension_in_user_class_collapses_to_i64() {
        assert_eq!(args::mono_dimension_in(&HirType::User(tid(5))), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_class_wrappers_collapse_to_i64() {
        let user = || Box::new(HirType::User(tid(5)));
        assert_eq!(
            args::mono_dimension_in(&HirType::HeapOwned(user())),
            Some("i64")
        );
        assert_eq!(
            args::mono_dimension_in(&HirType::HeapShared(user())),
            Some("i64")
        );
        assert_eq!(
            args::mono_dimension_in(&HirType::Borrow(user())),
            Some("i64")
        );
        assert_eq!(
            args::mono_dimension_in(&HirType::ArenaRef(user(), axle_hir::ArenaId::new(0))),
            Some("i64")
        );
    }

    #[test]
    fn test_mono_dimension_in_shared_of_class_collapses_to_i64() {
        // `Shared<Point>` lowers to `HeapShared<HeapOwned<User>>` — a nested
        // ownership wrapping around a class. It is a 64-bit refcounted
        // pointer, so it flattens to the `i64` dimension (the first step
        // toward collections of `Shared` elements). The old one-level check
        // rejected this shape as "no flat ABI"; `peel_class_id` reaches the
        // class through the nesting.
        let shared_owned_class = HirType::HeapShared(Box::new(HirType::HeapOwned(Box::new(
            HirType::User(tid(5)),
        ))));
        assert_eq!(args::mono_dimension_in(&shared_owned_class), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_primitive_defers_to_hir() {
        // Narrow ints / bool / char fold to `i32`; `f32` to `f64`.
        assert_eq!(args::mono_dimension_in(&HirType::I8), Some("i32"));
        assert_eq!(args::mono_dimension_in(&HirType::Bool), Some("i32"));
        assert_eq!(args::mono_dimension_in(&HirType::F32), Some("f64"));
        assert_eq!(args::mono_dimension_in(&HirType::I64), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_wrapped_primitive_has_no_flat_abi() {
        // `Wrapper<primitive>` is not a class id — it correctly fails.
        assert_eq!(
            args::mono_dimension_in(&HirType::HeapShared(Box::new(HirType::I32))),
            None
        );
    }

    #[test]
    fn test_mono_dimension_in_composite_returns_none() {
        assert_eq!(
            args::mono_dimension_in(&HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Static(4),
            }),
            None
        );
        assert_eq!(
            args::mono_dimension_in(&HirType::Tuple(vec![HirType::I32, HirType::I32].into())),
            None
        );
        assert_eq!(
            args::mono_dimension_in(&HirType::Nullable(Box::new(HirType::I32))),
            None
        );
    }

    #[test]
    fn test_wrap_class_or_handle_heap_class_wraps_heapowned() {
        let mut ctx = LowerCtx::new();
        let id = tid(7);
        // A registered (non-handle) class wraps in `HeapOwned`.
        ctx.naming.sigs.class_type_ids.insert(id);
        assert_eq!(
            wrap_class_or_handle(&ctx, id),
            HirType::HeapOwned(Box::new(HirType::User(id)))
        );
    }

    #[test]
    fn test_wrap_class_or_handle_handle_class_stays_bare() {
        let ctx = LowerCtx::new();
        // An id absent from `class_type_ids` (a handle class) stays bare.
        assert_eq!(wrap_class_or_handle(&ctx, tid(8)), HirType::User(tid(8)));
    }
}
