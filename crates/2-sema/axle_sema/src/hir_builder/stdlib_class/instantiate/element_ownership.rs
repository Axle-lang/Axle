//! Per-instance element-ownership re-derivation for carried generic
//! collection bodies (`ArrayList` / `HashMap` / `HashSet`).
//!
//! Pipeline role: runs inside `method_clone::substitute_body_types`, right
//! after `BodySubstituter` has rewritten `TypeParam(i) → args[i]`, so the
//! element type is concrete. Entry invariant: the body is a `carried_body`
//! method that is *not* an [`internal_helper_fids`] member (the caller gates
//! those out — see [`super::method_clone::substitute_body_types`]). Exit
//! invariant: every user-facing store of a `Shared<U>` element into the
//! backing array carries a balancing `RefcountInc`.
//!
//! Why this exists: the instantiated collection class's *destructor* is
//! synthesised fresh per instance (`synth_dtor`), so it already classifies
//! the backing `Shared<U>[]` field as `RefcountDec` and releases each live
//! element. But the mutator *body* is carried from the stdlib build (element
//! was an abstract `TypeParam`), so `refcount_balance` never saw a `Shared` to
//! increment. Without the matching inc the element is under-counted: the
//! destructor's dec frees it while a caller co-owner still holds it
//! (use-after-free).
//!
//! Targeting: two filters, both necessary.
//! - **Per store**: only a store whose value is a **parameter** read
//!   (`self.data[i] = value`, the element handed to the mutator) is a new
//!   co-owner. An internal buffer copy (`self.data[i] = oldData[i]`, a *move*
//!   during grow) must NOT be inc'd — the old buffer is freed without a
//!   per-element dec, so the reference moves rather than co-owns.
//! - **Per method**: the inc is applied only to a *public mutator*, never an
//!   [`internal_helper_fids`] member. `HashMap.__insertRaw` stores a parameter
//!   too, but it is reached from `__rehashInto` with a *moved* element — incing
//!   there would double-count across every rehash. The public `put` / `add` is
//!   the sole genuine co-ownership entry point.
//!
//! `ArrayList.set` stores a parameter too and IS inc'd here — soundly: it
//! returns the displaced element, moving that prior co-ownership out to the
//! caller, so the new inc and the returned-out reference balance. `removeAt`
//! compacts into a fresh buffer (its copies are `Index = Index` moves, not
//! param stores, so they are not inc'd) and the removed element leaves via the
//! return value — no param store, nothing to inc.
//!
//! Reclaim paths that overwrite a still-live slot without moving it out
//! (`HashMap.put` over an existing key, an insert into a `remove` tombstone)
//! are closed by [`super::element_reclaim`]: a sibling rewrite that
//! drops the displaced element (via a [`HirStmtKind::ReclaimSlot`]) before the
//! store, and — for a move-in owned `string` element — stamps the source
//! parameter `ContainerMove::Consumes` so a use-after-move fires E0501. A
//! null (fresh / cleared) slot is a no-op drop, so a plain insert is
//! unaffected; the internal-helper gate keeps the reclaim out of the rehash
//! moves exactly as the store-inc gate does. An owned-class element
//! (`HeapOwned<User(_)>`) is `ContainerMove::Consumes`-stamped too, but
//! carries **no** reclaim: a plain class has no destructor, so nothing frees
//! the element (the container's teardown does not either), and an unmatched
//! per-slot free would corrupt. The consume stamp alone is what the escape
//! pass reads (`OwnershipFacts::moves_into_container`) to keep the moved-in
//! `new Class()` heap-resident — otherwise a loop-local instance is
//! stack-promoted and every stored element aliases one reused frame slot.

use std::collections::HashSet;

use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite, HirVisit};
use axle_hir::{
    ArraySize, FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirField, HirLValue,
    HirStmt, HirStmtKind, HirType, MethodId, NodeBuilder, NodeIdAllocator, TypeId,
};

use crate::hir_builder::ctx::LowerCtx;

/// Field indices of a collection instance whose backing array holds
/// **owned** `string` elements: the template field is a dynamic array of a
/// type parameter (`T[]`) whose concrete argument at this instantiation is
/// `string`. The caller stamps `(instance_id, index)` into
/// `HirProgram::owned_string_array_fields`, which `synth_dtor` reads to
/// classify the field as `ArrayElementCleanup::FreeString` — so the
/// instance's synthesised destructor frees each live `string` slot.
///
/// Keyed on the *template* field being `TypeParam(i)[]` (a monomorphised
/// generic element), never a plain `string[]` field: a user class with a
/// literal `string[]` field is not from a type parameter, so it is never
/// stamped and its elements stay unfreed. This bounds the string-teardown
/// blast radius to instantiated generic collections — the aliasing
/// double-free a global `string[]` flip would risk is deferred to the
/// ownership-move hardening step.
pub(super) fn owned_string_array_fields(
    template_fields: &[HirField],
    resolved_args: &[HirType],
) -> Vec<u32> {
    template_fields
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let HirType::Array {
                size: ArraySize::Dynamic,
                elem,
            } = &f.ty
            else {
                return None;
            };
            let HirType::TypeParam(idx) = elem.as_ref() else {
                return None;
            };
            matches!(resolved_args.get(*idx as usize), Some(HirType::String)).then_some(i as u32)
        })
        .collect()
}

/// The `FunctionId`s of collection methods that are invoked *by a sibling
/// method of the same collection* — its internal helpers, as opposed to the
/// public mutators only user code reaches.
///
/// This is the structural signal that decides where an element store-inc is
/// sound, without hard-coding any collection's name. A `Shared<U>` element
/// store inside a public mutator (`ArrayList.add`, `HashMap.put`) co-owns a
/// fresh element handed in by the user — it needs an inc. The *same* store
/// shape inside an internal helper (`HashMap.__insertRaw`, reached from
/// `__rehashInto` with an element copied out of the old buffer) is fed a
/// *moved* element — incrementing it would double-count across every rehash.
/// Membership here marks the latter; [`insert_element_incs`] is applied only
/// to non-members.
///
/// This membership is *necessary but imprecise*. Necessary: `__insertRaw` is
/// the one member that both takes an element param and param-stores it, and its
/// only caller (`__rehashInto`) passes an `Index` read of the old buffer — a
/// move — so incing there would over-count on every rehash. Imprecise: it also
/// captures public API methods that merely happen to be reached from a sibling
/// (`ArrayList.sort()` and `sortDescending()` via the `sort(dir : Sort)`
/// overload, `indexOf` via `contains`). That imprecision costs nothing only
/// because none of those param-stores an element, so their membership has no
/// inc to strip — the **per-store** filter is what absorbs it.
///
/// CONSTRAINT for future collection methods: the two filters only compose while
/// no method is both in this set *and* a param-storer of a *fresh* element. A
/// method that calls a public element-storing mutator internally (`addAll`
/// calling `self.add(x)`, a copy constructor, …) puts that mutator in this set
/// and strips its inc on **every** call — including direct user calls —
/// under-counting the element into a double-free. Such a method must store
/// elements through its own un-shared path, not by calling `add`/`put`. Lifting
/// the constraint means testing the *origin* of the stored value (a
/// backing-store read = move) instead of reachability, which is interprocedural
/// (a param is moved-in iff every intra-class call site passes a backing-store
/// read) and additionally needs to know whether the source buffer is abandoned:
/// an `addAll` reading a live foreign container must not dec its source.
pub(super) fn internal_helper_fids(
    ctx: &LowerCtx,
    class_id: TypeId,
    methods: &[FunctionId],
) -> HashSet<FunctionId> {
    let mut collector = CalleeCollector {
        ctx,
        class_id,
        out: HashSet::new(),
    };
    for &fid in methods {
        if let Some(f) = ctx.program.functions.get(fid.0 as usize) {
            collector.visit_block(&f.body);
        }
    }
    collector.out
}

/// Resolve a `(defining class, MethodId)` call target — the shape an
/// intra-collection `self.helper(...)` call lowers to — back to the
/// `FunctionId` whose body it runs, by matching the `MethodId` against the
/// class's registered method table (walking the inheritance chain, as
/// `resolution::resolve_method` does).
fn resolve_method_fid(ctx: &LowerCtx, class: TypeId, method: MethodId) -> Option<FunctionId> {
    ctx.program.base_chain(class).find_map(|c| {
        ctx.naming
            .sigs
            .method_tables
            .get(&c)?
            .values()
            .flatten()
            .find(|e| e.method == method)
            .map(|e| e.function)
    })
}

/// Collects every sibling-method `FunctionId` that the walked bodies call
/// through a `Method` target on the same collection class.
struct CalleeCollector<'a> {
    ctx: &'a LowerCtx,
    class_id: TypeId,
    out: HashSet<FunctionId>,
}

impl HirVisit for CalleeCollector<'_> {
    fn visit_call_target(&mut self, target: &HirCallTarget) {
        if let HirCallTarget::Method { class, method } = target {
            if *class == self.class_id {
                if let Some(fid) = resolve_method_fid(self.ctx, *class, *method) {
                    self.out.insert(fid);
                }
            }
        }
    }
}

/// Prepend a `RefcountInc` before every `self.<arr>[i] = <param>` store of a
/// `HeapShared` element in a carried collection body. The destructor's
/// per-element `RefcountDec` (synthesised per instance) is the matching half.
/// The caller applies this only to a public mutator (not an
/// [`internal_helper_fids`] member), so the inc'd store always co-owns a
/// fresh user-supplied element rather than a moved one.
pub(super) fn insert_element_incs(body: &mut HirBlock, ids: &mut NodeIdAllocator) {
    let mut walker = IncWalker { ids };
    walker.rewrite_block(body);
}

struct IncWalker<'a> {
    ids: &'a mut NodeIdAllocator,
}

impl IncWalker<'_> {
    /// `Some(param_read)` when `value` is a bare parameter read of a strong
    /// shared reference — the element handed to `add`/`put`, a fresh
    /// co-owner. An `Index` read (a grow/rehash buffer copy) or any other
    /// shape returns `None`: it is a move or not a co-ownership.
    fn co_owning_param(value: &HirExpr) -> Option<&HirExpr> {
        match &value.kind {
            HirExprKind::Param(_) if matches!(value.ty, HirType::HeapShared(_)) => Some(value),
            _ => None,
        }
    }

    fn mk_inc_stmt(&mut self, source: &HirExpr, span: axle_diagnostics::Span) -> HirStmt {
        let class_id = source.ty.peel_class_id();
        let inner = self.build_expr(span, source.ty.clone(), source.kind.clone());
        let inc = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), span)
    }
}

impl NodeBuilder for IncWalker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for IncWalker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if matches!(a.target, HirLValue::Index { .. }) {
                    if let Some(src) = Self::co_owning_param(&a.value) {
                        let inc = self.mk_inc_stmt(src, stmt.span);
                        out.push(inc);
                    }
                }
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}
