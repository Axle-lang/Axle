//! Per-instance element-ownership re-derivation for carried generic collection
//! bodies (`ArrayList` / `HashMap` / `HashSet`).
//!
//! Pipeline role: runs inside `method_clone::substitute_body_types`, right after
//! `BodySubstituter` rewrote `TypeParam(i) → args[i]`, so the element type is
//! concrete. Entry invariant: the body is a `carried_body` method that is not an
//! [`internal_helper_fids`] member. Exit invariant: every user-facing store of a
//! `Shared<U>` element into the backing array carries a balancing `RefcountInc`.
//!
//! Why: the instantiated class's *destructor* is synthesised fresh per instance
//! (`synth_destructors`), so it classifies the backing `Shared<U>[]` field as
//! `RefcountDec` and releases each live element — but the mutator *body* is carried
//! from the stdlib build (its element was an abstract `TypeParam`), so
//! `refcount_balance` never saw a `Shared` to increment. Without the matching inc
//! the element is under-counted: the destructor's dec frees it while a caller
//! co-owner still holds it (use-after-free).
//!
//! Targeting: two filters, both necessary.
//! - **Per store**: only a store whose value is a **parameter** read
//!   (`self.data[i] = value`) is a new co-owner. An internal buffer copy
//!   (`self.data[i] = oldData[i]`, a *move* during grow) must NOT be inc'd — the
//!   old buffer is freed without a per-element dec, so the reference moves rather
//!   than co-owns.
//! - **Per method**: only a *public mutator*, never an [`internal_helper_fids`]
//!   member. `HashMap.__insertRaw` stores a parameter too, but is reached from
//!   `__rehashInto` with a *moved* element — incing there would double-count
//!   across every rehash. Public `put` / `add` is the sole co-ownership entry.
//!
//! `ArrayList.set` is inc'd soundly — it returns the displaced element, moving that
//! prior co-ownership out to the caller, so the new inc and the returned-out
//! reference balance. `removeAt` compacts into a fresh buffer (its copies are
//! `Index = Index` moves) and the removed element leaves via the return value.
//!
//! Reclaim paths that overwrite a still-live slot without moving it out
//! (`HashMap.put` over an existing key, an insert into a `remove` tombstone)
//! are closed by [`super::element_reclaim`]: a sibling rewrite that drops the
//! displaced element (via [`HirStmtKind::ReclaimSlot`]) before the store, and
//! stamps the source parameter `ContainerMove::Consumes` for a move-in owned
//! `string` element, so a use-after-move fires E0501. A null slot is a no-op
//! drop.
//!
//! An owned-class element (`HeapOwned<User(_)>`) is `Consumes`-stamped as well
//! and owes whatever its own classification says — `DtorThenFree` when it
//! declares a destructor or carries a heap field, nothing when it owns nothing,
//! an unmatched per-slot free being a corruption. The consume stamp keeps a
//! moved-in `new Class()` heap-resident, else a loop-local instance is
//! stack-promoted and every stored element aliases one reused frame slot.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, LocalId, MethodId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirField, HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite, HirVisit};

use axle_sema_facts::ownership::rc;

use crate::hir_builder::ctx::LowerCtx;

/// Field indices of a collection instance whose backing array holds
/// **owned** `string` elements — what the caller stamps into
/// [`axle_hir::program::HirProgram::owned_string_array_fields`], where the shape, the reader and
/// the bound on which fields qualify are all stated.
///
/// Keyed on the *template* field being `TypeParam(i)[]` (a monomorphised
/// generic element), never a plain `string[]` field.
pub(super) fn owned_string_array_fields(
    template_fields: &[HirField],
    resolved_args: &[HirType],
) -> Vec<FieldIndex> {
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
            matches!(resolved_args.get(*idx as usize), Some(HirType::String))
                .then_some(FieldIndex::at(i))
        })
        .collect()
}

/// The [`FunctionId`]s of collection methods that are invoked *by a sibling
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
/// move — so incing there would over-count on every rehash.
///
/// Imprecise: it also captures public API methods that merely happen to be
/// reached from a sibling (`ArrayList.sort()` and `sortDescending()` via the
/// `sort(dir : Sort)` overload, `indexOf` via `contains`). That imprecision
/// costs nothing only because none of those param-stores an element, so their
/// membership has no inc to strip — the **per-store** filter is what absorbs
/// it.
///
/// CONSTRAINT on collection methods: the two filters only compose while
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
        if let Some(f) = ctx.program.try_function(fid) {
            collector.visit_block(&f.body);
        }
    }
    collector.out
}

/// Resolve a `(defining class, MethodId)` call target — the shape an
/// intra-collection `self.helper(...)` call lowers to — back to the
/// [`FunctionId`] whose body it runs, by matching the [`MethodId`] against the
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
///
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
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                self.place_inc(&a.target, &a.value, stmt.span, out);
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }

    /// The store shape reached in a block's **value position** (`{ data[i] = v
    /// }`) is not a statement, so the statement walk never sees it and its inc
    /// would be skipped — the element would be stored under-counted.
    ///
    /// Prepending to the statements the value expression follows is the order a
    /// statement-position store gets.
    fn rewrite_block_result(&mut self, block: &mut HirBlock) {
        let span = block.span;
        let mut out = Vec::new();
        if let Some(result) = block.result.as_ref() {
            if let HirExprKind::Assign(a) = &result.kind {
                self.place_inc(&a.target, &a.value, span, &mut out);
            }
        }
        block.stmts.append(&mut out);
    }
}

impl IncWalker<'_> {
    /// Prepend the inc a `self.<arr>[i] = <param>` store of a co-owning element
    /// owes, when the store has that shape at all.
    fn place_inc(
        &mut self,
        target: &HirLValue,
        value: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if !matches!(target, HirLValue::Index { .. }) {
            return;
        }
        let Some(src) = Self::co_owning_param(value) else {
            return;
        };
        let inc = self.mk_inc_stmt(src, span);
        out.push(inc);
    }
}

/// Prefix every `return` of a **strong `Shared` projection** with the
/// `RefcountInc` that makes the value the caller receives a co-owner of its
/// own — the return half of the pairing [`insert_element_incs`] writes for a
/// store.
///
/// A carried body was concluded by the stdlib build, where the element was
/// `TypeParam`, so `refcount_balance::return_co_own_inc`'s gate
/// (`HirType::is_strong_refcounted`) answered false and no inc was ever written; and
/// `refcount_balance` skips a carried body, so the decision is never retaken.
/// The clone is where the element is concrete, so it is the clone that gets
/// the inc — the same reason the two element passes beside it run at all.
///
/// The rule is `return_co_own_inc`'s, verbatim: a balanced-strong `Shared`
/// whose source resolves to a pure projection, and not to a bare `Local` (a
/// returned local is already the caller's).
///
/// Deliberately **not** gated on the internal-helper test that guards the store
/// passes: a store inside a rehash helper is a move, but a helper that
/// *returns* a stored element hands a reference out like any other reader.
pub(super) fn insert_return_incs(new_fn: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let local_tys: HashMap<LocalId, HirType> =
        new_fn.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let mut walker = ReturnIncWalker { ids, local_tys };
    walker.rewrite_block(&mut new_fn.body);
}

struct ReturnIncWalker<'a> {
    ids: &'a mut NodeIdAllocator,
    local_tys: HashMap<LocalId, HirType>,
}

impl ReturnIncWalker<'_> {
    /// The inc a `return value` owes, or `None` when it owes none.
    fn return_inc(&mut self, value: &HirExpr, span: Span) -> Option<HirStmt> {
        if !value.ty.is_strong_refcounted() {
            return None;
        }
        let rc::RcInitSource::AliasIncDue(src) = rc::classify_init(value, &self.local_tys) else {
            return None;
        };
        if matches!(src.kind, HirExprKind::Local(_)) {
            return None;
        }
        let class_id = src.ty.peel_class_id();
        let mut inner = src.clone();
        axle_hir::build::refresh_subtree_ids(&mut inner, self.ids);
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
        Some(HirStmt::new(HirStmtKind::Expression(inc), span))
    }
}

impl NodeBuilder for ReturnIncWalker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for ReturnIncWalker<'_> {
    /// The block's own result is a return in value position and is not a
    /// `HirStmt`, so the statement walk never sees it; the inc goes last, which
    /// is where the result is evaluated from.
    fn rewrite_block_result(&mut self, block: &mut HirBlock) {
        let span = block.span;
        let inc = match block.result.as_ref() {
            Some(result) => self.return_inc(result, span),
            None => None,
        };
        if let Some(inc) = inc {
            block.stmts.push(inc);
        }
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            if let Some(inc) = self.return_inc(value, stmt.span) {
                out.push(inc);
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// What an `ArrayList<T>` instance owns, read off the program's stamp table.
/// These are the only observations a test has of the teardown's element
/// release, so each assertion names the field index it reads.
#[cfg(test)]
mod source_ownership_tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::verdict::FieldSlot;

    use axle_hir::program::HirProgram;

    use crate::tests::analyze_code;

    /// Position of `data : T[]`, the backing array, in `ArrayList<T>`.
    const DATA_FIELD: u32 = 0;
    /// Position of `len : i64` in `ArrayList<T>`.
    const LEN_FIELD: u32 = 1;
    /// Position of `cap : i64` in `ArrayList<T>`.
    const CAP_FIELD: u32 = 2;
    const ONE_INSTANCE: usize = 1;

    const STRING_LIST: &str = "use std::collections::ArrayList;\n\
        fn main() : i32 { let xs : ArrayList<string> = new ArrayList<string>(); return 0; }";

    const INTEGER_LIST: &str = "use std::collections::ArrayList;\n\
        fn main() : i32 { let xs : ArrayList<i32> = new ArrayList<i32>(); return 0; }";

    const STRING_AND_INTEGER_LISTS: &str = "use std::collections::ArrayList;\n\
        fn main() : i32 { let xs : ArrayList<string> = new ArrayList<string>(); \
        let ys : ArrayList<i32> = new ArrayList<i32>(); return 0; }";

    const TWO_USES_OF_ONE_CLASS_ELEMENT: &str = "use std::collections::ArrayList;\n\
        class Wrap { pub a : i32; Wrap() { self.a = 1; } }\n\
        fn main() : i32 { let xs : ArrayList<Wrap> = new ArrayList<Wrap>(); \
        let ys : ArrayList<Wrap> = new ArrayList<Wrap>(); return 0; }";

    /// The ids of every minted type whose name starts with `prefix`.
    fn instances_named(program: &HirProgram, prefix: &str) -> Vec<TypeId> {
        program
            .types
            .iter()
            .filter(|(_, def)| def.name().starts_with(prefix))
            .map(|(id, _)| *id)
            .collect()
    }

    /// An `ArrayList<string>` owns its backing array: each element is a string
    /// the teardown must free, and the stamp is what it reads.
    #[test]
    fn test_array_list_of_strings_stamps_its_backing_array_as_owned() {
        let hir = analyze_code(STRING_LIST).expect("the fixture must be accepted");
        let ids = instances_named(&hir, "ArrayList<string>");
        assert!(!ids.is_empty(), "the instance must be minted");
        assert!(
            ids.iter()
                .any(|id| hir.owned_string_array_fields.contains(&FieldSlot {
                    origin: *id,
                    index: FieldIndex::new(DATA_FIELD)
                })),
            "the backing array must carry the owned-string stamp"
        );
    }

    /// Only the array is stamped: the length and capacity are integers and own
    /// nothing, so a stamp on them would free a value that is not a pointer.
    #[test]
    fn test_array_list_of_strings_does_not_stamp_its_scalar_fields() {
        let hir = analyze_code(STRING_LIST).expect("the fixture must be accepted");
        let ids = instances_named(&hir, "ArrayList<string>");
        assert!(!ids.is_empty(), "the instance must be minted");
        for id in &ids {
            assert!(!hir.owned_string_array_fields.contains(&FieldSlot {
                origin: *id,
                index: FieldIndex::new(LEN_FIELD)
            }));
            assert!(!hir.owned_string_array_fields.contains(&FieldSlot {
                origin: *id,
                index: FieldIndex::new(CAP_FIELD)
            }));
        }
    }

    /// The same program over integers: the element type is not `string`, so the
    /// filter that admits only string arrays must answer no for this instance.
    #[test]
    fn test_array_list_of_integers_stamps_no_owned_string_field() {
        let hir = analyze_code(INTEGER_LIST).expect("the fixture must be accepted");
        let ids = instances_named(&hir, "ArrayList<i32>");
        assert!(!ids.is_empty(), "the instance must be minted");
        assert!(
            !hir.owned_string_array_fields
                .iter()
                .any(|slot| ids.contains(&slot.origin)),
            "an integer list owns no string elements"
        );
    }

    /// Two element types are two classes: each instance is minted once and is
    /// a distinct type from the other.
    #[test]
    fn test_array_lists_of_two_element_types_mint_two_distinct_instances() {
        let hir = analyze_code(STRING_AND_INTEGER_LISTS).expect("the fixture must be accepted");
        let strings = instances_named(&hir, "ArrayList<string>");
        let integers = instances_named(&hir, "ArrayList<i32>");
        assert!(!strings.is_empty(), "the string instance must be minted");
        assert!(!integers.is_empty(), "the integer instance must be minted");
        assert!(
            strings.iter().all(|id| !integers.contains(id)),
            "one type cannot serve two element types"
        );
    }

    /// Two uses at one element type reuse the cached instance: a second mint
    /// would give the teardown two copies of the same release.
    #[test]
    fn test_array_list_used_twice_at_one_element_type_mints_one_instance() {
        let hir =
            analyze_code(TWO_USES_OF_ONE_CLASS_ELEMENT).expect("the fixture must be accepted");
        assert_eq!(instances_named(&hir, "ArrayList<Wrap").len(), ONE_INSTANCE);
    }
}
