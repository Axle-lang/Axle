//! Synthesise a destructor for every class that owns heap-backed
//! fields but declares no explicit `drop()`.
//!
//! Without it a class like the pure-Axle `HashMap` (three `malloc<T>`
//! field buffers) leaks those buffers when an instance is destroyed:
//! `hir_passes::drop_insertion` releases only *local* bindings, never
//! a class's own fields, and the destructor registry
//! ([`axle_hir::TypeIndices`]) is otherwise populated solely from
//! explicit `destructor` blocks.
//!
//! Pipeline role: AST→HIR is complete and the naming table is frozen.
//! This fills the one gap lowering leaves — implicit field cleanup —
//! by appending a `Destructor`-kind [`HirFunction`] whose body frees
//! each owned field. Appending takes a fresh `FunctionId` (`= len`),
//! so no existing id shifts. Must run **before** `run_pre_check`: the
//! escape/arena promotion and the drop passes read the destructor
//! registry, and codegen invokes the registered dtor on the
//! refcount→0 / stack-drop paths.
//!
//! Scope: covers every owned-field shape that leaks otherwise —
//! dynamic arrays (`T[]`, freed via `FreeArray`), `HeapShared<T>`
//! (released via `RefcountDec`), single-object `HeapOwned<T>`
//! (dtor-then-`free`), and `HeapWeak<T>` (released via
//! `WeakDec` — without it the parent's weak slot never reaches zero and
//! the cycle-break a `Weak` edge provides never reclaims the block).
//!
//! Inheritance follows the derived-before-base chain: a destructor
//! (synthesised or explicit) releases the class's **own** fields only,
//! then invokes the nearest ancestor destructor on the same object
//! pointer (`StackDtor` — dtor-only, no free). A subclass with no
//! owned fields of its own still gets a chain-only destructor when an
//! ancestor has one, so a base `drop()` body always runs for derived
//! instances. An explicit destructor keeps its user body as written
//! (it owns the cleanup of its class's fields — the registry forbids
//! two dtors per class); the chain statement is appended after it.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    CrateId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirParameter,
    HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, NodeIdAllocator, ParamId,
    StringElemOwnership, TypeId,
};

pub(crate) mod field_cleanup;
mod owned_string_fields;
mod stamp;

use field_cleanup::{field_cleanup_stmt, is_owned_heap_field, owned_field_cleanup, OwnedField};
use stamp::stamp_dtor_origins;

/// A class that needs a synthesised destructor, with everything the
/// body builder needs — collected under a shared borrow of the
/// program, then drained once the mutable `push_function` phase
/// begins.
struct DtorPlan {
    class_id: TypeId,
    class_name: String,
    span: axle_diagnostics::Span,
    owned: Vec<OwnedField>,
    /// Nearest ancestor with a destructor — invoked on the same object
    /// pointer after this class's own fields are released. `None` for
    /// a chain root.
    chain_base: Option<TypeId>,
    /// Crate the class belongs to, so the synthesised dtor is mangled
    /// like every other symbol of a dependency crate. `HirTypeDef::Class`
    /// carries no crate id, so it is read from any function bound to the
    /// class (method / ctor / static); [`CrateId::ROOT`] when the class
    /// exposes none (a heap-field class with no functions — degenerate,
    /// and ROOT keeps the single-crate behaviour unchanged).
    crate_id: CrateId,
}

/// Map every class to the crate it belongs to, inferred from any
/// function whose kind is bound to that class (`Method` / `StaticMethod`
/// / `Constructor` / `Destructor`). First binding wins (matching a linear
/// `find`); a class with no such function is absent and falls back to
/// [`CrateId::ROOT`] at the read site. Built once — O(functions) — so the
/// per-class crate lookup during plan synthesis stays O(1).
fn class_crate_map(program: &HirProgram) -> HashMap<TypeId, CrateId> {
    let mut map: HashMap<TypeId, CrateId> = HashMap::new();
    for f in &program.functions {
        if let Some(class) = f.kind.class() {
            map.entry(class).or_insert(f.crate_id);
        }
    }
    map
}

/// Append a synthesised destructor to every class that owns heap
/// fields (or inherits a destructor to chain to) and has no explicit
/// one, and append the base-chain statement to explicit destructors.
/// See the module docs.
pub(crate) fn run(program: &mut HirProgram) {
    // Classes that already own an explicit destructor — must never gain
    // a second one (the registry asserts one dtor per class).
    let explicit: HashSet<TypeId> = program
        .functions
        .iter()
        .filter_map(|f| match f.kind {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            _ => None,
        })
        .collect();

    // Which `string` fields hold an allocation this object owes a release for
    // — the one owning shape a field's *type* cannot answer. Computed before
    // the own-heap-field flag below, which has to count them: a class whose
    // only owning field is a string owes a teardown exactly as one holding a
    // buffer does.
    let owned_strings = owned_string_fields::owned_string_fields(program);

    // Per-class base edge, flattened-layout length, and own-heap-field
    // flag, snapshotted so the chain walks below never re-borrow
    // `program.types`.
    let mut bases: HashMap<TypeId, Option<TypeId>> = HashMap::new();
    let mut fields_len: HashMap<TypeId, usize> = HashMap::new();
    let mut owns_heap: HashSet<TypeId> = HashSet::new();
    for (tid, def) in &program.types {
        // A struct joins on the same terms and with no base: it is a value,
        // but a field of it can still hold an allocation, and the value going
        // out of scope is the only moment that allocation stops being
        // reachable. Left out, its fields are storage no pass ever decides
        // about — which is a leak with nothing to say so.
        let (base, fields) = match def {
            HirTypeDef::Class { base, fields, .. } | HirTypeDef::Exception { base, fields, .. } => {
                (*base, fields)
            }
            HirTypeDef::Struct { fields, .. } => (None, fields),
            HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                continue
            }
        };
        bases.insert(*tid, base);
        fields_len.insert(*tid, fields.len());
        let owns = fields
            .iter()
            .enumerate()
            .any(|(i, f)| is_owned_heap_field(&f.ty) || owned_strings.contains(&(*tid, i as u32)));
        if owns {
            owns_heap.insert(*tid);
        }
    }

    // A field holding a **value** whose own type owns heap storage makes this
    // type own it too, one level up: the inner value has no binding of its
    // own, so nothing but the outer teardown can reach it. Closed to a
    // fixpoint because the chain has no bound — `A { b: B }`, `B { c: C }`,
    // `C { buf: i32[] }` — and asking the question one level deep would leave
    // `A` walking past `b`.
    //
    // Separate from `is_owned_heap_field`, which answers from the type alone:
    // this answer depends on the set being built, so it is built here rather
    // than asked circularly there.
    let value_fields: HashMap<TypeId, Vec<TypeId>> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let fields = match def {
                HirTypeDef::Struct { fields, .. }
                | HirTypeDef::Class { fields, .. }
                | HirTypeDef::Exception { fields, .. } => fields,
                HirTypeDef::Trait { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                    return None
                }
            };
            let held: Vec<TypeId> = fields
                .iter()
                .filter_map(|f| match &f.ty {
                    HirType::User(inner) => Some(*inner),
                    _ => None,
                })
                .collect();
            (!held.is_empty()).then_some((*tid, held))
        })
        .collect();
    loop {
        let grew: Vec<TypeId> = value_fields
            .iter()
            .filter(|(tid, held)| {
                !owns_heap.contains(tid) && held.iter().any(|h| owns_heap.contains(h))
            })
            .map(|(tid, _)| *tid)
            .collect();
        if grew.is_empty() {
            break;
        }
        owns_heap.extend(grew);
    }

    // Every class this run leaves with a destructor: the explicit set,
    // every class that owns a heap field (`T[]` / `Shared<U>`), and —
    // transitively — every subclass of such a class (it needs a
    // chain-only dtor so the ancestor teardown runs for its
    // instances). Element classification must see this FULL set — an
    // `Inner[]` field of `Outer` needs `DtorThenFree(Inner)` when
    // `Inner` itself gets a synthesised dtor this same run, even
    // though that function isn't on the program yet. (`drop_insertion`
    // sees it too: it rebuilds its registry from `program.functions`
    // after this pass appends the dtors.)
    let mut all_dtors: HashSet<TypeId> = explicit.union(&owns_heap).copied().collect();
    loop {
        let grew: Vec<TypeId> = bases
            .iter()
            .filter(|(tid, base)| {
                !all_dtors.contains(tid) && base.is_some_and(|b| all_dtors.contains(&b))
            })
            .map(|(tid, _)| *tid)
            .collect();
        if grew.is_empty() {
            break;
        }
        all_dtors.extend(grew);
    }

    // The chain target of a class's destructor: its nearest ancestor
    // that has (or receives this run) a destructor. Depth-bounded like
    // `assignability::is_subclass_of` — a cycle is rejected upstream
    // (E0032), the bound is defence in depth.
    let nearest_dtor_base = |tid: TypeId| -> Option<TypeId> {
        let mut probe = bases.get(&tid).copied().flatten();
        for _ in 0..axle_common::limits::MAX_INHERITANCE_DEPTH {
            let b = probe?;
            if all_dtors.contains(&b) {
                return Some(b);
            }
            probe = bases.get(&b).copied().flatten();
        }
        None
    };

    // `(class, field index)` of every collection backing `string[]` field
    // that owns its elements — stamped at instantiation, read here to
    // classify the field as `FreeString`. Cloned so the plan build below can
    // borrow `program.types` immutably in the same expression.
    let owned_string = program.owned_string_array_fields.clone();

    // Class → crate map, built once so each plan's crate lookup is O(1)
    // instead of a full `program.functions` scan per class.
    let class_to_crate = class_crate_map(program);

    // Snapshot the synthesis plan under a shared borrow before the
    // mutable `push_function` calls.
    let plans: Vec<DtorPlan> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let base = bases.get(tid).copied().flatten();
            let own_from = base.and_then(|b| fields_len.get(&b).copied()).unwrap_or(0);
            let chain_base = nearest_dtor_base(*tid);
            let mut plan = plan_for_class(
                *tid,
                def,
                &explicit,
                &all_dtors,
                &owned_string,
                &owned_strings,
                own_from,
                chain_base,
            )?;
            plan.crate_id = class_to_crate.get(tid).copied().unwrap_or(CrateId::ROOT);
            Some(plan)
        })
        .collect();

    // An explicit destructor participates in the same chain: its body
    // gains the base-dtor invocation as its final statement, so a
    // subclass `drop()` does not skip the ancestor teardown.
    // Idempotent — a body whose tail already chains to that base (a
    // carried stdlib dtor re-entering synthesis) is left untouched.
    let chained_explicit: Vec<(usize, TypeId)> = program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let HirFunctionKind::Destructor { class, .. } = f.kind else {
                return None;
            };
            let base = nearest_dtor_base(class)?;
            let tail_already_chains = f.body.stmts.last().is_some_and(
                |s| matches!(&s.kind, HirStmtKind::StackDtor { class: c, .. } if *c == base),
            );
            (!tail_already_chains).then_some((i, base))
        })
        .collect();

    // Publish the synthesised-dtor class set (exactly the classes we
    // append a dtor for) so the arena owned-graph promotion can tell a
    // synth-only dtor from a user one. Set before the early return so it
    // is authoritative whenever any plan exists.
    program.synth_dtor_classes = plans.iter().map(|p| p.class_id).collect();

    if plans.is_empty() && chained_explicit.is_empty() {
        stamp_dtor_origins(program);
        return;
    }

    let mut ids = program.take_node_id_allocator();
    for (idx, base) in chained_explicit {
        let f = &mut program.functions[idx];
        let HirFunctionKind::Destructor { class, self_param } = f.kind else {
            continue;
        };
        let stmt = base_dtor_chain_stmt(&mut ids, class, self_param, base, f.span);
        f.body.stmts.push(stmt);
    }
    for plan in plans {
        let body = build_body(
            &mut ids,
            plan.class_id,
            plan.span,
            &plan.owned,
            plan.chain_base,
        );
        let f = HirFunction {
            name: axle_hir::naming::dtor_of(&plan.class_name),
            kind: HirFunctionKind::Destructor {
                class: plan.class_id,
                self_param: ParamId::new(0),
            },
            // The receiver crosses the ABI as a pointer, like every
            // method / explicit destructor: the StackDtor /
            // refcount-drop call sites pass the object pointer, so a
            // by-value param would mis-decode it and free garbage.
            params: vec![HirParameter::self_ptr(plan.class_id, plan.span)],
            return_type: HirType::Unit,
            body,
            span: plan.span,
            crate_id: plan.crate_id,
            ..Default::default()
        };
        program.push_function(f);
    }
    program.restore_node_id_allocator(ids);
    stamp_dtor_origins(program);
}

/// The destructor plan for one type definition, or `None` when it
/// needs no synthesised destructor: not a class, already declares one,
/// or has neither own heap fields to release nor an ancestor
/// destructor to chain to.
///
/// `explicit` gates the skip (never synthesise a second dtor for a
/// class that already has one); `all_dtors` drives per-element cleanup
/// classification (so a `T[]` whose element is a class getting a
/// synthesised dtor this run routes through `DtorThenFree`).
#[allow(clippy::too_many_arguments)]
fn plan_for_class(
    tid: TypeId,
    def: &HirTypeDef,
    explicit: &HashSet<TypeId>,
    all_dtors: &HashSet<TypeId>,
    owned_string: &HashSet<(TypeId, u32)>,
    owned_strings: &HashSet<(TypeId, u32)>,
    own_from: usize,
    chain_base: Option<TypeId>,
) -> Option<DtorPlan> {
    // An `exception` shares the class dtor path — it is a heap aggregate
    // that can own heap fields (`exception E { items: i32[] }`), so it needs
    // the same field-cleanup + base-chain teardown. It is non-generic, so it
    // never hits the template skip below.
    //
    // **Exhaustive, deliberately.** A `_ =>` here answers "no teardown" for
    // every variant nobody thought about, and that answer is indistinguishable
    // from "this one owns nothing" at the only place it is read. A struct sat
    // on the wrong side of exactly such an arm: its fields' allocations were
    // never released and nothing was red. A new `HirTypeDef` must break this
    // match and be classified, which is what makes the omission impossible
    // rather than merely absent.
    let (name, fields, span, is_generic_template) = match def {
        HirTypeDef::Class {
            name,
            fields,
            span,
            type_params,
            ..
        } => (name, fields, span, !type_params.is_empty()),
        HirTypeDef::Exception {
            name, fields, span, ..
        } => (name, fields, span, false),
        // A struct is a value with no base and no header, and its fields can
        // own. The teardown runs where the value dies — a local's scope exit —
        // through the same `StackDtor` a stack-promoted class uses.
        HirTypeDef::Struct {
            name,
            fields,
            span,
            type_params,
            ..
        } => (name, fields, span, !type_params.is_empty()),
        // An enum's payload is released by `DropEnumPayload`, keyed on the
        // variant a value actually holds — a per-type destructor could not
        // know which. A trait names no storage: a value is always some
        // implementor, and that type's own teardown runs. An alias is a second
        // name for a type that answers this question itself.
        HirTypeDef::Enum { .. } | HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => {
            return None
        }
    };
    if explicit.contains(&tid) {
        return None;
    }
    // A generic *template* (`class ArrayList<T>`, `type_params` non-empty)
    // is never instantiated as a value: only its monomorphised copies
    // (empty `type_params`, concrete `type_args`) are constructed and
    // dropped. Synthesising a dtor for the raw template would classify a
    // `T[]` field on a `TypeParam` element — a cleanup that can never run
    // — and pollute the destructor registry `drop_insertion`/escape read.
    // Skip it: the concrete instantiations still get their own dtors.
    if is_generic_template {
        return None;
    }
    // `fields` is the base-first FLATTENED layout (`prepend_base_fields`);
    // the inherited prefix (`..own_from`, the base's own flattened length)
    // is skipped — those fields belong to the chained ancestor destructor,
    // which releases them exactly once. The layout index (`i`) stays the
    // flattened one: the field GEP addresses the full object layout.
    let owned: Vec<OwnedField> = fields
        .iter()
        .enumerate()
        .skip(own_from)
        .filter_map(|(i, f)| {
            let string_elems = if owned_string.contains(&(tid, i as u32)) {
                StringElemOwnership::Owned
            } else {
                StringElemOwnership::Borrowed
            };
            let owns_string = owned_strings.contains(&(tid, i as u32));
            owned_field_cleanup(&f.ty, all_dtors, string_elems, owns_string).map(|cleanup| {
                OwnedField {
                    index: i as u32,
                    ty: f.ty.clone(),
                    cleanup,
                }
            })
        })
        .collect();
    if owned.is_empty() && chain_base.is_none() {
        return None;
    }
    Some(DtorPlan {
        class_id: tid,
        class_name: name.clone(),
        span: *span,
        owned,
        chain_base,
        // Overwritten in `run` once `program` is in scope (`plan_for_class`
        // holds no program handle); ROOT is the single-crate fallback.
        crate_id: CrateId::ROOT,
    })
}

/// Build the destructor body: one cleanup statement per owned field,
/// in reverse declaration order (LIFO, mirroring scope-exit cleanup),
/// then the base-destructor chain call — derived releases before base,
/// mirroring construction order.
fn build_body(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    owned: &[OwnedField],
    chain_base: Option<TypeId>,
) -> HirBlock {
    let mut stmts: Vec<HirStmt> = owned
        .iter()
        .rev()
        .map(|field| field_cleanup_stmt(ids, class_id, span, field))
        .collect();
    if let Some(base) = chain_base {
        stmts.push(base_dtor_chain_stmt(
            ids,
            class_id,
            ParamId::new(0),
            base,
            span,
        ));
    }
    HirBlock::new(stmts, span)
}

/// `StackDtor { class: base, ptr: this }` — invoke the nearest
/// ancestor's destructor on the same object pointer. `StackDtor` is
/// dtor-only (no free): the releasing site that invoked the
/// most-derived dtor still owns the allocation, and each dtor in the
/// chain releases only its own fields, so every field is freed exactly
/// once. Only emitted when the base has (or receives this run) a
/// registered destructor — codegen's `lower_stack_dtor` errors on a
/// missing registry entry.
fn base_dtor_chain_stmt(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    self_param: ParamId,
    base: TypeId,
    span: axle_diagnostics::Span,
) -> HirStmt {
    let this = HirExpr::new(
        ids.fresh(),
        span,
        HirType::heap_owned_class(class_id),
        HirExprKind::Param(self_param),
    );
    HirStmt::new(
        HirStmtKind::StackDtor {
            class: base,
            ptr: this,
        },
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArrayElementCleanup, ArraySize, DtorOrigin, Finalization, HirField, HirFunctionKind,
        Visibility,
    };

    fn class_with_fields(name: &str, fields: Vec<(&str, HirType)>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.to_string(),
            base: None,
            traits: Vec::new(),
            fields: fields
                .into_iter()
                .map(|(n, ty)| HirField {
                    name: n.to_string(),
                    ty,
                    span: Span::dummy(),
                    visibility: Visibility::Public,
                })
                .collect(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    fn dyn_arr(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    fn count_dtors(program: &HirProgram, class: TypeId) -> usize {
        program
            .functions
            .iter()
            .filter(
                |f| matches!(f.kind, HirFunctionKind::Destructor { class: c, .. } if c == class),
            )
            .count()
    }

    #[test]
    fn synthesises_dtor_for_owned_array_field() {
        let mut p = HirProgram::new();
        let cid = TypeId::new(7);
        p.types.push((
            cid,
            class_with_fields(
                "Buf",
                vec![("data", dyn_arr(HirType::I8)), ("n", HirType::I64)],
            ),
        ));
        run(&mut p);
        assert_eq!(count_dtors(&p, cid), 1, "one synthesised destructor");
        let dtor = p
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == cid))
            .unwrap();
        // One cleanup statement — the array field only (the i64 is POD).
        assert_eq!(dtor.body.stmts.len(), 1);
        assert!(matches!(
            dtor.body.stmts[0].kind,
            HirStmtKind::FreeArray { .. }
        ));
    }

    #[test]
    fn skips_class_with_explicit_destructor() {
        let mut p = HirProgram::new();
        let cid = TypeId::new(3);
        p.types.push((
            cid,
            class_with_fields("Buf", vec![("data", dyn_arr(HirType::I8))]),
        ));
        // Pre-existing explicit destructor for the same class.
        p.push_function(HirFunction {
            name: "Buf::__dtor".into(),
            kind: HirFunctionKind::Destructor {
                class: cid,
                self_param: ParamId::new(0),
            },
            body: HirBlock::new(Vec::new(), Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        assert_eq!(count_dtors(&p, cid), 1, "no second destructor synthesised");
    }

    /// A `Weak<T>` field is released by the synthesised destructor with a
    /// `WeakDec`. Without it the parent's weak slot never reaches zero, so
    /// the refcount block leaks and the cycle-break a `Weak` edge provides
    /// never reclaims it.
    #[test]
    fn synthesises_weak_dec_for_weak_field() {
        let mut p = HirProgram::new();
        let cid = TypeId::new(9);
        p.types.push((
            cid,
            class_with_fields(
                "Node",
                vec![(
                    "parent",
                    HirType::HeapWeak(Box::new(HirType::User(TypeId::new(9)))),
                )],
            ),
        ));
        run(&mut p);
        assert_eq!(count_dtors(&p, cid), 1, "Weak field class gets a dtor");
        let dtor = p
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == cid))
            .unwrap();
        match &dtor.body.stmts[0].kind {
            HirStmtKind::Expression(e) => assert!(
                matches!(e.kind, HirExprKind::WeakDec(_)),
                "Weak field must release via WeakDec, got {:?}",
                e.kind
            ),
            other => panic!("expected Expression(WeakDec), got {other:?}"),
        }
    }

    /// A collection instance whose backing `string[]` field is stamped
    /// element-owning frees each live slot via `FreeString`. An unstamped
    /// `string[]` field of the same shape stays `None` (its elements may
    /// alias) — the gate that bounds the string-teardown blast radius.
    #[test]
    fn stamped_string_array_field_uses_free_string() {
        let mut p = HirProgram::new();
        let owned = TypeId::new(20);
        let plain = TypeId::new(21);
        p.types.push((
            owned,
            class_with_fields("OwnedKeys", vec![("keys", dyn_arr(HirType::String))]),
        ));
        p.types.push((
            plain,
            class_with_fields("PlainKeys", vec![("keys", dyn_arr(HirType::String))]),
        ));
        // Only the first class's field is stamped element-owning.
        p.owned_string_array_fields.insert((owned, 0));
        run(&mut p);

        let owned_dtor = p
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == owned))
            .expect("owned class gets a synthesised dtor");
        assert!(
            matches!(
                &owned_dtor.body.stmts[0].kind,
                HirStmtKind::FreeArray { element_cleanup, .. }
                    if *element_cleanup == ArrayElementCleanup::FreeString
            ),
            "stamped string[] field frees each slot via FreeString"
        );

        let plain_dtor = p
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == plain))
            .expect("plain class gets a synthesised dtor");
        assert!(
            matches!(
                &plain_dtor.body.stmts[0].kind,
                HirStmtKind::FreeArray { element_cleanup, .. }
                    if *element_cleanup == ArrayElementCleanup::None
            ),
            "unstamped string[] field leaves its elements alone"
        );
    }

    #[test]
    fn skips_pod_only_class() {
        let mut p = HirProgram::new();
        let cid = TypeId::new(5);
        p.types.push((
            cid,
            class_with_fields("Point", vec![("x", HirType::I64), ("y", HirType::I64)]),
        ));
        run(&mut p);
        assert_eq!(count_dtors(&p, cid), 0, "POD class gets no destructor");
    }

    /// An owner whose `Inner[]` element type *also* gets a synthesised
    /// dtor this same run must free each element through that dtor
    /// (`DtorThenFree`), not as a bare buffer (`None`). Locks the
    /// `all_dtors` augmentation: the element classifier sees `Inner` as
    /// having a destructor even though its function isn't pushed yet.
    #[test]
    fn owner_of_dtor_owning_array_uses_dtor_then_free() {
        let mut p = HirProgram::new();
        let inner = TypeId::new(10);
        let outer = TypeId::new(11);
        // `Inner` owns a heap buffer → gets a synthesised dtor.
        p.types.push((
            inner,
            class_with_fields("Inner", vec![("buf", dyn_arr(HirType::I8))]),
        ));
        // `Outer` owns an `Inner[]`.
        p.types.push((
            outer,
            class_with_fields("Outer", vec![("items", dyn_arr(HirType::User(inner)))]),
        ));
        run(&mut p);
        assert_eq!(count_dtors(&p, inner), 1, "Inner gets a synthesised dtor");
        assert_eq!(count_dtors(&p, outer), 1, "Outer gets a synthesised dtor");
        let outer_dtor = p
            .functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == outer))
            .unwrap();
        match &outer_dtor.body.stmts[0].kind {
            HirStmtKind::FreeArray {
                element_cleanup, ..
            } => assert!(
                matches!(element_cleanup, ArrayElementCleanup::DtorThenFree(c) if *c == inner),
                "Outer's Inner[] must free each element via Inner's dtor, got {:?}",
                element_cleanup,
            ),
            other => panic!("expected FreeArray, got {:?}", other),
        }
    }

    fn class_with_base(name: &str, base: TypeId, fields: Vec<(&str, HirType)>) -> HirTypeDef {
        match class_with_fields(name, fields) {
            HirTypeDef::Class {
                name,
                traits,
                fields,
                methods,
                type_params,
                type_args,
                template_id,
                span,
                facts,
                ..
            } => HirTypeDef::Class {
                name,
                base: Some(base),
                traits,
                fields,
                methods,
                type_params,
                type_args,
                template_id,
                span,
                facts,
            },
            other => other,
        }
    }

    fn dtor_of_class(p: &HirProgram, class: TypeId) -> &HirFunction {
        p.functions
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class: c, .. } if c == class))
            .unwrap()
    }

    /// A subclass dtor releases its OWN fields only (flattened layout
    /// index preserved for the GEP) and chains to the base dtor last.
    #[test]
    fn test_run_subclass_frees_own_fields_only_then_chains() {
        let mut p = HirProgram::new();
        let base = TypeId::new(20);
        let sub = TypeId::new(21);
        p.types.push((
            base,
            class_with_fields("Base", vec![("a", dyn_arr(HirType::I8))]),
        ));
        p.types.push((
            sub,
            class_with_base(
                "Sub",
                base,
                vec![("a", dyn_arr(HirType::I8)), ("b", dyn_arr(HirType::I8))],
            ),
        ));
        run(&mut p);
        let dtor = dtor_of_class(&p, sub);
        assert_eq!(dtor.body.stmts.len(), 2, "own free + base chain");
        match &dtor.body.stmts[0].kind {
            HirStmtKind::FreeArray { ptr, .. } => match &ptr.kind {
                HirExprKind::Field(f) => {
                    assert_eq!(f.index, 1, "own field keeps its flattened layout index")
                }
                other => panic!("expected Field receiver, got {other:?}"),
            },
            other => panic!("expected FreeArray, got {other:?}"),
        }
        assert!(
            matches!(dtor.body.stmts[1].kind, HirStmtKind::StackDtor { class, .. } if class == base),
            "tail statement chains to the base dtor"
        );
    }

    /// A POD subclass of a dtor-bearing base still gets a destructor —
    /// chain-only — so the ancestor teardown runs for its instances.
    #[test]
    fn test_run_pod_subclass_of_dtor_base_gets_chain_only_dtor() {
        let mut p = HirProgram::new();
        let base = TypeId::new(30);
        let sub = TypeId::new(31);
        p.types.push((
            base,
            class_with_fields("Base", vec![("a", dyn_arr(HirType::I8))]),
        ));
        p.types.push((
            sub,
            class_with_base(
                "Sub",
                base,
                vec![("a", dyn_arr(HirType::I8)), ("tag", HirType::I64)],
            ),
        ));
        run(&mut p);
        let dtor = dtor_of_class(&p, sub);
        assert_eq!(dtor.body.stmts.len(), 1, "chain-only body");
        assert!(
            matches!(dtor.body.stmts[0].kind, HirStmtKind::StackDtor { class, .. } if class == base)
        );
    }

    /// An explicit subclass dtor gains the base-chain statement as its
    /// tail — and a second run leaves the body unchanged (idempotent).
    #[test]
    fn test_run_explicit_dtor_gains_base_chain_and_is_idempotent() {
        let mut p = HirProgram::new();
        let base = TypeId::new(40);
        let sub = TypeId::new(41);
        p.types.push((
            base,
            class_with_fields("Base", vec![("a", dyn_arr(HirType::I8))]),
        ));
        p.types.push((
            sub,
            class_with_base("Sub", base, vec![("tag", HirType::I64)]),
        ));
        p.push_function(HirFunction {
            name: axle_hir::naming::dtor_of("Sub"),
            kind: HirFunctionKind::Destructor {
                class: sub,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_ptr(sub, Span::dummy())],
            return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        let dtor = dtor_of_class(&p, sub);
        assert_eq!(dtor.body.stmts.len(), 1, "chain appended to the user body");
        assert!(
            matches!(dtor.body.stmts[0].kind, HirStmtKind::StackDtor { class, .. } if class == base)
        );
        run(&mut p);
        let dtor = dtor_of_class(&p, sub);
        assert_eq!(dtor.body.stmts.len(), 1, "second run appends nothing");
    }

    /// A subclass whose own destructor is synthesised, but whose base wrote a
    /// `drop()`, is **`UserEffecting`** — and the reason the fact exists.
    ///
    /// `DtorOrigin` reads `Synthesised` for that subclass, truthfully: the
    /// compiler wrote the function. But its tail invokes the base's
    /// user-written body, so the teardown runs user code. A tier that reclaims
    /// in bulk and reads the *origin* would conclude "nothing to run" and skip
    /// the user's `drop()` at the moment it recycles the chunk. Nothing else in
    /// this file distinguishes the two, which is why the assertion pairs them:
    /// origin `Synthesised`, finalization `UserEffecting`, on one class.
    #[test]
    fn test_finalization_folds_a_user_drop_up_the_base_chain() {
        let mut p = HirProgram::new();
        // `push_type`, not a hand-minted id: the stamp writes through
        // `types_def_mut`, which resolves only ids this program minted — a
        // fabricated one leaves every fact at its default and the assertions
        // below would be reading `Default` rather than a verdict.
        let base = p.push_type(class_with_fields("Base", vec![("tag", HirType::I64)]));
        // Flattened layout: the base's field first, then Sub's own — which is
        // what makes `buf` Sub's and gives it a field-release dtor of its own.
        let sub = p.push_type(class_with_base(
            "Sub",
            base,
            vec![("tag", HirType::I64), ("buf", dyn_arr(HirType::I32))],
        ));
        let plain = p.push_type(class_with_fields("Plain", vec![("n", HirType::I64)]));
        let owner = p.push_type(class_with_fields(
            "Owner",
            vec![("buf", dyn_arr(HirType::I32))],
        ));
        // The base's destructor is the user's: outside `synth_dtor_classes`.
        p.push_function(HirFunction {
            name: axle_hir::naming::dtor_of("Base"),
            kind: HirFunctionKind::Destructor {
                class: base,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_ptr(base, Span::dummy())],
            return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);

        let facts_of = |p: &HirProgram, want: TypeId| {
            p.type_def(want)
                .class_facts()
                .map(|f| (f.dtor, f.finalization))
                .expect("the class carries facts")
        };

        let (sub_origin, sub_final) = facts_of(&p, sub);
        assert!(
            matches!(sub_origin, DtorOrigin::Synthesised(_)),
            "the compiler wrote Sub's own destructor: {sub_origin:?}"
        );
        assert_eq!(
            sub_final,
            Finalization::UserEffecting,
            "Sub's teardown chains into Base's user `drop()`, so it runs user \
             code — reading the origin alone would call this inert and a bulk \
             reclaim would skip the drop"
        );
        assert!(sub_final.runs_user_code());

        // The other two verdicts, so a stamp that answered `UserEffecting`
        // everywhere would fail here rather than pass the assertion above.
        assert_eq!(facts_of(&p, base).1, Finalization::UserEffecting);
        assert_eq!(
            facts_of(&p, plain).1,
            Finalization::Trivial,
            "a class with no destructor anywhere runs nothing"
        );
        assert_eq!(
            facts_of(&p, owner).1,
            Finalization::FieldRelease,
            "a synthesised field-release dtor with no user code in its chain"
        );
    }

    /// The stamped origin must agree with `synth_dtor_classes` for every class
    /// that ends up with a destructor: in the set means synthesised (and
    /// elidable by the owned-graph promotion), outside it means user-written
    /// (whose body may do anything and is never elided). The equality is the
    /// guard that makes reading the field instead of the set safe.
    #[test]
    fn test_synth_dtor_stamped_origin_equals_the_synth_class_set() {
        let mut p = HirProgram::new();
        let owner = p.push_type(class_with_fields(
            "Owner",
            vec![("buf", dyn_arr(HirType::I32))],
        ));
        let hand = p.push_type(class_with_fields(
            "Hand",
            vec![("buf", dyn_arr(HirType::I32))],
        ));
        p.push_function(HirFunction {
            name: "Hand::__dtor".into(),
            kind: HirFunctionKind::Destructor {
                class: hand,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_ptr(hand, Span::dummy())],
            return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);

        for (id, def) in &p.types {
            let Some(facts) = def.class_facts() else {
                continue;
            };
            let Some(fid) = facts.dtor.function() else {
                continue;
            };
            assert_eq!(
                matches!(facts.dtor, DtorOrigin::Synthesised(_)),
                p.synth_dtor_classes.contains(id),
                "class {id:?}: the field and the set must agree"
            );
            assert!(
                matches!(p.functions[fid.0 as usize].kind,
                    HirFunctionKind::Destructor { class, .. } if class == *id),
                "the stamped id must name this class's destructor"
            );
        }
        assert!(p
            .type_def(owner)
            .class_facts()
            .is_some_and(|f| f.dtor.is_elidable()));
        assert!(p
            .type_def(hand)
            .class_facts()
            .is_some_and(|f| !f.dtor.is_elidable()));
    }

    /// A class the pass leaves without a destructor keeps the default — no
    /// destructor to run. Anything else would have codegen call a function the
    /// class never got.
    #[test]
    fn test_synth_dtor_class_without_a_destructor_keeps_the_default() {
        let mut p = HirProgram::new();
        let plain = p.push_type(class_with_fields("Plain", vec![("n", HirType::I32)]));
        run(&mut p);
        assert_eq!(
            p.type_def(plain).class_facts().map(|f| f.dtor),
            Some(DtorOrigin::None)
        );
    }
}
