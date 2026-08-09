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

mod body_subst;
mod bounds;
mod element_ownership;
mod element_reclaim;
mod free_fn;
mod match_type_fold;
mod method_clone;
mod queries;
mod subst;
mod table_rebuild;
mod when_materialise;

pub(in crate::hir_builder) use free_fn::monomorphise_call as monomorphise_free_fn_call;

pub(crate) use queries::method_substitution;
use queries::wrap_class_or_handle;
pub(crate) use subst::{contains_type_param, map_user_ids, rebind_kind_class, substitute};

use super::synthesize;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;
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

/// FFI mono dimension of a concrete type argument.
///
/// Wraps [`HirType::mono_dimension`] for primitives and extends it
/// for class types: any class id — whether an `i64`-handle stdlib
/// class or an 8-byte heap pointer — collapses to the `i64` mono
/// dimension, because both are 64-bit-wide values at the ABI level
/// (`stdlib_handle_classes` lower to an `i64` raw pointer; non-handle
/// class ids are heap pointers, also 64-bit).
///
/// - Any value that reduces to a **class** through ownership wrappers —
///   `User(id)`, `HeapOwned<User>`, `HeapShared<HeapOwned<User>>`
///   (`Shared<Point>`), `Weak<User>`, `Borrow<User>`, `ArenaRef<User>`,
///   `User?` — → `Some("i64")`, since every such value is a 64-bit pointer
///   at the ABI. [`HirType::peel_class_id`] is the canonical reducer.
/// - Anything else falls through to [`HirType::mono_dimension`].
///
/// Only a wrapper that bottoms out in a **class** is flattened. A wrapper
/// around a primitive — `HeapShared<i32>`, `Borrow<i64>` — has no class id,
/// so it falls through to `mono_dimension`, which returns `None` for every
/// wrapper: a primitive is never passed by reference across the generic FFI
/// boundary (the surface is `ArrayList<i32>`, never `ArrayList<Shared<i32>>`),
/// so it is correctly rejected as "no flat ABI".
///
/// `Shared<Class>` is accepted (a refcounted class element): a carried
/// collection co-owns each element soundly. The per-instance
/// `element_ownership` pass inc's each public-mutator element store, and the
/// instance's synthesised destructor decs each live slot once — balanced
/// co-ownership across grows / rehashes (see
/// `.claude/plans/owned-collections.md`).
///
/// Handle classes MUST collapse to `"i64"`, never `"i32"`: a 64-bit raw
/// pointer routed through the `_i32` mono dimension would silently truncate
/// every `ArrayList<File>` / `HashMap<…, Socket>` store at the call boundary.
pub(crate) fn mono_dimension_in(ty: &HirType) -> Option<&'static str> {
    if ty.peel_class_id().is_some() {
        return Some(axle_hir::ty::MONO_DIM_I64);
    }
    ty.mono_dimension()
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
    let (template_params, template_fields, template_methods, template_base, template_traits) =
        match template_def {
            HirTypeDef::Class {
                type_params,
                fields,
                methods,
                base,
                traits,
                ..
            } if !type_params.is_empty() => (type_params, fields, methods, base, traits),
            HirTypeDef::Class { type_params, .. } if type_params.is_empty() => {
                ctx.errors
                    .push(SemanticError::non_generic_class_with_type_args(name, span));
                return Some(HirType::Error);
            }
            // Non-class named type — let the standard resolver handle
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

    let resolved_args: Vec<HirType> = generic_args
        .iter()
        .map(|g| resolve_type(ctx, g, span))
        .collect();

    // Forwarded generic (`class ArrayList<T> implements List<T>`):
    // don't materialise — the real instantiation happens at user
    // sites with concrete args. The template itself is never allocated
    // through this value (it only names a trait type *inside* the
    // template body), but route it through `wrap_class_or_handle` so its
    // representation matches every other success path: a class template
    // surfaces as `HeapOwned<User>`, a handle template stays bare.
    if resolved_args.iter().any(contains_type_param) {
        return Some(wrap_class_or_handle(ctx, template_id));
    }

    // An arg that failed to resolve (`ArrayList<Unknown>`) already
    // pushed its E0014 in `resolve_type`. Bail before the mono-dim scan
    // so we don't stack a second, redundant `generic_arg_no_flat_abi`
    // diagnostic on the same span for the one underlying cause.
    if resolved_args.iter().any(|a| matches!(a, HirType::Error)) {
        return Some(HirType::Error);
    }

    // Refuse args with no flat ABI shape (Array, Tuple, …).
    let mut mono_dims: Vec<&'static str> = Vec::with_capacity(resolved_args.len());
    for (idx, arg) in resolved_args.iter().enumerate() {
        match mono_dimension_in(arg) {
            Some(dim) => mono_dims.push(dim),
            None => {
                ctx.errors
                    .push(SemanticError::generic_arg_no_flat_abi(name, idx + 1, span));
                return Some(HirType::Error);
            }
        }
    }

    // Verify each concrete argument satisfies its parameter's trait
    // bounds (`class Cache<K: Hashable, V>` rejects a non-Hashable `K`).
    if !bounds::verify(ctx, template_id, &resolved_args, span) {
        return Some(HirType::Error);
    }

    // Cache on the CONCRETE arguments (identity), not the FFI dimension,
    // so each concrete instance keeps its own exact `type_args` (closing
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
    let instance_id = ctx.program.push_type(HirTypeDef::Class {
        name: pretty_name,
        base: template_base,
        traits: template_traits,
        fields: substituted_fields,
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: resolved_args.clone(),
        template_id: Some(template_id),
        span,
        facts: axle_hir::ClassFacts {
            origin,
            ..Default::default()
        },
    });
    // A stdlib generic instantiation shares the frozen-layout contract of
    // its template (see `HirProgram::stdlib_classes`): keep its header.
    ctx.program.stdlib_classes.insert(instance_id);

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
    if let Some(HirTypeDef::Class { methods: slot, .. }) = ctx.program.types_def_mut(instance_id) {
        *slot = instance_methods;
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

    table_rebuild::clone_field_layout(ctx, template_id, instance_id, &resolved_args);
    table_rebuild::rebuild_method_table(ctx, template_id, instance_id, &fid_map);

    // Materialise each `when T : Bound` gated method whose bound is satisfied
    // by this instantiation's concrete arguments — added to the instance's
    // method table so a normal call resolves it (§5.11.1). A non-satisfying
    // group is left out, so its call stays an ordinary `E0015`.
    when_materialise::materialise(ctx, &inst);

    ctx.generic_instances.insert(cache_key, instance_id);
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
        assert_eq!(mono_dimension_in(&HirType::User(tid(5))), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_class_wrappers_collapse_to_i64() {
        let user = || Box::new(HirType::User(tid(5)));
        assert_eq!(mono_dimension_in(&HirType::HeapOwned(user())), Some("i64"));
        assert_eq!(mono_dimension_in(&HirType::HeapShared(user())), Some("i64"));
        assert_eq!(mono_dimension_in(&HirType::Borrow(user())), Some("i64"));
        assert_eq!(
            mono_dimension_in(&HirType::ArenaRef(user(), axle_hir::ArenaId::new(0))),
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
        assert_eq!(mono_dimension_in(&shared_owned_class), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_primitive_defers_to_hir() {
        // Narrow ints / bool / char fold to `i32`; `f32` to `f64`.
        assert_eq!(mono_dimension_in(&HirType::I8), Some("i32"));
        assert_eq!(mono_dimension_in(&HirType::Bool), Some("i32"));
        assert_eq!(mono_dimension_in(&HirType::F32), Some("f64"));
        assert_eq!(mono_dimension_in(&HirType::I64), Some("i64"));
    }

    #[test]
    fn test_mono_dimension_in_wrapped_primitive_has_no_flat_abi() {
        // `Wrapper<primitive>` is not a class id — it correctly fails.
        assert_eq!(
            mono_dimension_in(&HirType::HeapShared(Box::new(HirType::I32))),
            None
        );
    }

    #[test]
    fn test_mono_dimension_in_composite_returns_none() {
        assert_eq!(
            mono_dimension_in(&HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Static(4),
            }),
            None
        );
        assert_eq!(
            mono_dimension_in(&HirType::Tuple(vec![HirType::I32, HirType::I32])),
            None
        );
        assert_eq!(
            mono_dimension_in(&HirType::Nullable(Box::new(HirType::I32))),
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
