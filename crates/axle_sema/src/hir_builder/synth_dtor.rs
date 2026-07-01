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
//! the cycle-break a `Weak` edge provides never reclaims the block). A
//! class that already declares its own destructor is left untouched (the
//! registry forbids two dtors per class, and the explicit body owns its
//! cleanup). Multi-level inheritance is out of scope here.

use std::collections::HashSet;

use axle_hir::{
    ArrayElementCleanup, ArraySize, CrateId, HirBlock, HirExpr, HirExprKind, HirFieldExpr,
    HirFunction, HirFunctionKind, HirParameter, HirProgram, HirStmt, HirStmtKind, HirType,
    HirTypeDef, NodeIdAllocator, ParamId, StringElemOwnership, TypeId,
};

/// `true` for a field whose value owns a heap allocation this pass
/// knows how to release. The element cleanup of an owned `T[]` reuses
/// the shared [`ArrayElementCleanup::classify`] so a synthesised dtor
/// and a local's scope-exit cleanup release the same element shape.
///
/// `string_elems` gates the `string[]` field: a collection backing array
/// stamped element-owning at instantiation passes
/// [`StringElemOwnership::Owned`] (each live slot is `FreeString`d); a
/// plain user `string[]` field passes [`StringElemOwnership::Borrowed`]
/// and its elements are left alone.
fn owned_field_cleanup(
    ty: &HirType,
    has_dtor: &HashSet<TypeId>,
    string_elems: StringElemOwnership,
) -> Option<FieldCleanup> {
    match ty {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem,
        } => Some(FieldCleanup::FreeArray(ArrayElementCleanup::classify(
            elem,
            |c| has_dtor.contains(&c),
            string_elems,
        ))),
        HirType::HeapShared(_) => Some(FieldCleanup::RefcountDec),
        // A single-object `HeapOwned<T>` field owns one heap allocation:
        // dtor-then-free it at the parent's destruction (the `TypeId` is
        // `Some` only when the element class has its own destructor, run
        // before the free). Sound by single-ownership: the field is filled
        // only by an `own` / `new` value (a borrow would be E0513), so the
        // parent dtor is the sole releaser.
        HirType::HeapOwned(inner) => Some(FieldCleanup::DropObject(
            inner.peel_class_id().filter(|c| has_dtor.contains(c)),
        )),
        // A `Weak<T>` field releases one weak reference at the parent's
        // destruction (`axle_weak_decrement`) — NOT a strong dec. Without
        // it the weak slot never reaches zero and the refcount block leaks,
        // defeating the cycle-break a `Weak` edge exists to provide.
        HirType::HeapWeak(_) => Some(FieldCleanup::WeakDec),
        _ => None,
    }
}

/// `true` for a field type the synthesised destructor releases — kept in
/// lockstep with [`owned_field_cleanup`] so the `all_dtors` membership
/// test (which drives element-cleanup classification) and the actual
/// per-field cleanup never disagree.
fn is_owned_heap_field(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        } | HirType::HeapShared(_)
            | HirType::HeapOwned(_)
            | HirType::HeapWeak(_)
    )
}

/// The cleanup statement shape for one owned field.
enum FieldCleanup {
    FreeArray(ArrayElementCleanup),
    RefcountDec,
    /// Single-object `HeapOwned<T>` field — `libc::free` (and the
    /// element class destructor first, when the `TypeId` is `Some`).
    DropObject(Option<TypeId>),
    /// `HeapWeak<T>` field — release one weak reference (`WeakDec`).
    WeakDec,
}

/// One field to release: its layout index and the cleanup shape.
struct OwnedField {
    index: u32,
    ty: HirType,
    cleanup: FieldCleanup,
}

/// A class that needs a synthesised destructor, with everything the
/// body builder needs — collected under a shared borrow of the
/// program, then drained once the mutable `push_function` phase
/// begins.
struct DtorPlan {
    class_id: TypeId,
    class_name: String,
    span: axle_diagnostics::Span,
    owned: Vec<OwnedField>,
    /// Crate the class belongs to, so the synthesised dtor is mangled
    /// like every other symbol of a dependency crate. `HirTypeDef::Class`
    /// carries no crate id, so it is read from any function bound to the
    /// class (method / ctor / static); [`CrateId::ROOT`] when the class
    /// exposes none (a heap-field class with no functions — degenerate,
    /// and ROOT keeps the single-crate behaviour unchanged).
    crate_id: CrateId,
}

/// The crate a class belongs to, inferred from any function whose kind
/// is bound to that class (`Method` / `StaticMethod` / `Constructor` /
/// `Destructor`). Returns [`CrateId::ROOT`] when no such function
/// exists. Read once per class needing a synthesised destructor.
fn class_crate_id(program: &HirProgram, class: TypeId) -> CrateId {
    program
        .functions
        .iter()
        .find(|f| f.kind.class() == Some(class))
        .map(|f| f.crate_id)
        .unwrap_or(CrateId::ROOT)
}

/// Append a synthesised destructor to every class that owns heap
/// fields and has no explicit one. See the module docs.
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

    // Every class this run will give a destructor to: the explicit set
    // plus every class that owns a heap field (`T[]` / `Shared<U>`) and
    // lacks an explicit one. Element classification must see this FULL
    // set — an `Inner[]` field of `Outer` needs `DtorThenFree(Inner)`
    // when `Inner` itself gets a synthesised dtor this same run, even
    // though that function isn't on the program yet. (`drop_insertion`
    // sees it too: it rebuilds its registry from `program.functions`
    // after this pass appends the dtors.)
    let mut all_dtors = explicit.clone();
    for (tid, def) in &program.types {
        if let HirTypeDef::Class { fields, .. } = def {
            let owns_heap_field = fields.iter().any(|f| is_owned_heap_field(&f.ty));
            if owns_heap_field && !explicit.contains(tid) {
                all_dtors.insert(*tid);
            }
        }
    }

    // `(class, field index)` of every collection backing `string[]` field
    // that owns its elements — stamped at instantiation, read here to
    // classify the field as `FreeString`. Cloned so the plan build below can
    // borrow `program.types` immutably in the same expression.
    let owned_string = program.owned_string_array_fields.clone();

    // Snapshot the synthesis plan under a shared borrow before the
    // mutable `push_function` calls.
    let plans: Vec<DtorPlan> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let mut plan = plan_for_class(*tid, def, &explicit, &all_dtors, &owned_string)?;
            plan.crate_id = class_crate_id(program, *tid);
            Some(plan)
        })
        .collect();

    if plans.is_empty() {
        return;
    }

    let mut ids = program.take_node_id_allocator();
    for plan in plans {
        let body = build_body(&mut ids, plan.class_id, plan.span, &plan.owned);
        let f = HirFunction {
            name: axle_hir::naming::dtor_of(&plan.class_name),
            kind: HirFunctionKind::Destructor {
                class: plan.class_id,
                self_param: ParamId::new(0),
            },
            // The receiver crosses the ABI as a pointer, like every
            // method / explicit destructor: its type is
            // `HeapOwned<User(class)>`, not the by-value `User(class)`
            // that `HirParameter::self_param` defaults to. The
            // StackDtor / refcount-drop call sites pass the object
            // pointer, so a by-value param would mis-decode it and
            // free garbage. Mirrors `function::builder`.
            params: vec![HirParameter {
                ty: HirType::HeapOwned(Box::new(HirType::User(plan.class_id))),
                ..HirParameter::self_param(plan.class_id, plan.span)
            }],
            return_type: HirType::Unit,
            body,
            span: plan.span,
            crate_id: plan.crate_id,
            ..Default::default()
        };
        program.push_function(f);
    }
    program.restore_node_id_allocator(ids);
}

/// The destructor plan for one type definition, or `None` when it
/// needs no synthesised destructor: not a class, already declares one,
/// or owns no heap fields this pass can release.
///
/// `explicit` gates the skip (never synthesise a second dtor for a
/// class that already has one); `all_dtors` drives per-element cleanup
/// classification (so a `T[]` whose element is a class getting a
/// synthesised dtor this run routes through `DtorThenFree`).
fn plan_for_class(
    tid: TypeId,
    def: &HirTypeDef,
    explicit: &HashSet<TypeId>,
    all_dtors: &HashSet<TypeId>,
    owned_string: &HashSet<(TypeId, u32)>,
) -> Option<DtorPlan> {
    let HirTypeDef::Class {
        name, fields, span, ..
    } = def
    else {
        return None;
    };
    if explicit.contains(&tid) {
        return None;
    }
    // `fields` is the base-first FLATTENED layout (`prepend_base_fields`),
    // so this frees a subclass's *inherited* heap fields too. That is sound
    // ONLY because codegen invokes a single dtor — the most-derived one —
    // and never chains base→derived (verified: no base-dtor call site in
    // `axle_codegen`). Each inherited field is therefore released exactly
    // once. If codegen ever chains base dtors, this must switch to freeing
    // the class's *own* fields only (the inherited prefix length is known
    // from `field_layouts[base]`), or the inherited fields double-free.
    let owned: Vec<OwnedField> = fields
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let string_elems = if owned_string.contains(&(tid, i as u32)) {
                StringElemOwnership::Owned
            } else {
                StringElemOwnership::Borrowed
            };
            owned_field_cleanup(&f.ty, all_dtors, string_elems).map(|cleanup| OwnedField {
                index: i as u32,
                ty: f.ty.clone(),
                cleanup,
            })
        })
        .collect();
    if owned.is_empty() {
        return None;
    }
    Some(DtorPlan {
        class_id: tid,
        class_name: name.clone(),
        span: *span,
        owned,
        // Overwritten in `run` once `program` is in scope (`plan_for_class`
        // holds no program handle); ROOT is the single-crate fallback.
        crate_id: CrateId::ROOT,
    })
}

/// Build the destructor body: one cleanup statement per owned field,
/// in reverse declaration order (LIFO, mirroring scope-exit cleanup).
fn build_body(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    owned: &[OwnedField],
) -> HirBlock {
    let stmts = owned
        .iter()
        .rev()
        .map(|field| field_cleanup_stmt(ids, class_id, span, field))
        .collect();
    HirBlock::new(stmts, span)
}

/// The cleanup statement for one owned field: `FreeArray { this.field }`
/// for a dynamic array, `RefcountDec(this.field)` for a `Shared<U>`.
/// The `this.field` receiver is the `self` parameter — the same shape
/// `access::self_field_ref` builds for implicit field access, so
/// codegen resolves the field GEP from the layout index.
fn field_cleanup_stmt(
    ids: &mut NodeIdAllocator,
    class_id: TypeId,
    span: axle_diagnostics::Span,
    field: &OwnedField,
) -> HirStmt {
    let receiver = HirExpr::new(
        ids.fresh(),
        span,
        HirType::HeapOwned(Box::new(HirType::User(class_id))),
        HirExprKind::Param(ParamId::new(0)),
    );
    let field_expr = HirExpr::new(
        ids.fresh(),
        span,
        field.ty.clone(),
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index: field.index,
            origin: class_id,
            load_attrs: Default::default(),
        }),
    );
    match &field.cleanup {
        FieldCleanup::FreeArray(element_cleanup) => HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: field_expr,
                element_cleanup: element_cleanup.clone(),
            },
            span,
        ),
        FieldCleanup::RefcountDec => {
            let dec = HirExpr::new(
                ids.fresh(),
                span,
                HirType::Unit,
                HirExprKind::RefcountDec {
                    class_id: field.ty.peel_class_id(),
                    inner: Box::new(field_expr),
                },
            );
            HirStmt::new(HirStmtKind::Expression(dec), span)
        }
        // POD element → `Free`; element-with-dtor → `DropOwnedObject`
        // (calls `<class>::__dtor` then frees). `nullable: false` because a
        // `ctor_init`-checked field is never null — a null guard on a
        // non-null field load would mis-emit.
        FieldCleanup::DropObject(None) => HirStmt::new(HirStmtKind::Free(field_expr), span),
        FieldCleanup::DropObject(Some(class)) => HirStmt::new(
            HirStmtKind::DropOwnedObject {
                class_id: Some(*class),
                ptr: field_expr,
                nullable: false,
            },
            span,
        ),
        FieldCleanup::WeakDec => {
            let dec = HirExpr::new(
                ids.fresh(),
                span,
                HirType::Unit,
                HirExprKind::WeakDec(Box::new(field_expr)),
            );
            HirStmt::new(HirStmtKind::Expression(dec), span)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirField, HirFunctionKind};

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
                })
                .collect(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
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
}
