//! Unit tests of the `synth_destructors` module.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{CrateId, HirNodeId, ParamId, TypeId};
use axle_hir_core::naming::{self, Visibility};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{
    ArrayElementCleanup, DtorOrigin, FieldSlot, Finalization, HirFunctionKind,
};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirField, HirFunction, HirParameter, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::class_crates::ClassCrates;
use super::plan::DtorFacts;
use super::*;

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
        .filter(|f| matches!(f.kind, HirFunctionKind::Destructor { class: c, .. } if c == class))
        .count()
}

#[test]
fn synthesises_dtor_for_owned_array_field() {
    let mut p = HirProgram::new();
    let cid = TypeId::new(0);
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
    let cid = TypeId::new(0);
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

/// A `Buf` with one owned `data : i8[]` field and a `drop()` running `body`.
fn buf_with_explicit_drop(body: HirBlock) -> (HirProgram, TypeId) {
    let mut p = HirProgram::new();
    let cid = TypeId::new(0);
    p.types.push((
        cid,
        class_with_fields("Buf", vec![("data", dyn_arr(HirType::I8))]),
    ));
    p.push_function(HirFunction {
        name: "Buf::__dtor".into(),
        kind: HirFunctionKind::Destructor {
            class: cid,
            self_param: ParamId::new(0),
        },
        body,
        span: Span::dummy(),
        ..Default::default()
    });
    (p, cid)
}

/// `self.data` inside `Buf`'s destructor.
fn self_data(cid: TypeId) -> HirExpr {
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::heap_owned_class(cid),
        HirExprKind::Param(ParamId::new(0)),
    );
    HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        dyn_arr(HirType::I8),
        HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            FieldIndex::new(0),
            cid,
        )),
    )
}

fn explicit_dtor_stmts(p: &HirProgram, cid: TypeId) -> &[HirStmt] {
    let dtor = p
        .functions
        .iter()
        .find(|f| matches!(f.kind, HirFunctionKind::Destructor { class, .. } if class == cid))
        .expect("the explicit destructor stays");
    &dtor.body.stmts
}

/// A hand-written `drop()` that never names an owned field still releases it
/// after the user's body, as the synthesised destructor would; a second run
/// adds nothing, because the tail it appended names the field.
#[test]
fn test_run_explicit_dtor_gains_the_release_of_an_untouched_owned_field() {
    let (mut p, cid) = buf_with_explicit_drop(HirBlock::new(Vec::new(), Span::dummy()));
    run(&mut p);
    let stmts = explicit_dtor_stmts(&p, cid);
    assert_eq!(stmts.len(), 1, "one appended release, got {stmts:#?}");
    assert!(matches!(stmts[0].kind, HirStmtKind::FreeArray { .. }));
    run(&mut p);
    assert_eq!(
        explicit_dtor_stmts(&p, cid).len(),
        1,
        "a second run adds nothing"
    );
}

/// A body that releases the field itself keeps it: a tail release after
/// `drop self.data;` would read a place the ownership check marks dropped.
#[test]
fn test_run_explicit_dtor_leaves_a_field_the_body_releases_to_the_body() {
    let (mut p, cid) = buf_with_explicit_drop(HirBlock::new(Vec::new(), Span::dummy()));
    let release = HirStmt::new(HirStmtKind::Free(self_data(cid)), Span::dummy());
    p.functions[0].body.stmts.push(release);
    run(&mut p);
    let stmts = explicit_dtor_stmts(&p, cid);
    assert_eq!(
        stmts.len(),
        1,
        "only the user's own release, got {stmts:#?}"
    );
    assert!(matches!(stmts[0].kind, HirStmtKind::Free(_)));
}

/// The body's last statement, parked as the block's result, runs before the
/// tail: it may still read the field the tail releases.
#[test]
fn test_run_explicit_dtor_runs_a_parked_result_before_the_tail() {
    let tail_read = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::I64,
        HirExprKind::IntLiteral(1),
    );
    let mut body = HirBlock::new(Vec::new(), Span::dummy());
    body.result = Some(Box::new(tail_read));
    let (mut p, _) = buf_with_explicit_drop(body);
    run(&mut p);
    let dtor = &p.functions[0];
    assert!(
        dtor.body.result.is_none(),
        "the parked result became a statement"
    );
    assert!(matches!(
        dtor.body.stmts[0].kind,
        HirStmtKind::Expression(_)
    ));
    assert!(matches!(
        dtor.body.stmts[1].kind,
        HirStmtKind::FreeArray { .. }
    ));
}

/// A `Weak<T>` field is released by the synthesised destructor with a
/// `WeakDec`. Without it the parent's weak slot never reaches zero, so
/// the refcount block leaks and the cycle-break a `Weak` edge provides
/// never reclaims it.
#[test]
fn synthesises_weak_dec_for_weak_field() {
    let mut p = HirProgram::new();
    let cid = TypeId::new(0);
    p.types.push((
        cid,
        class_with_fields(
            "Node",
            vec![(
                "parent",
                HirType::HeapWeak(Box::new(HirType::User(TypeId::new(0)))),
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
    let owned = TypeId::new(0);
    let plain = TypeId::new(1);
    p.types.push((
        owned,
        class_with_fields("OwnedKeys", vec![("keys", dyn_arr(HirType::String))]),
    ));
    p.types.push((
        plain,
        class_with_fields("PlainKeys", vec![("keys", dyn_arr(HirType::String))]),
    ));
    // Only the first class's field is stamped element-owning.
    p.owned_string_array_fields.insert(FieldSlot {
        origin: owned,
        index: FieldIndex::new(0),
    });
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
    let cid = TypeId::new(0);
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
/// destructor-set augmentation: the element classifier sees `Inner` as
/// having a destructor even though its function isn't pushed yet.
#[test]
fn owner_of_dtor_owning_array_uses_dtor_then_free() {
    let mut p = HirProgram::new();
    let inner = TypeId::new(0);
    let outer = TypeId::new(1);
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
    let base = TypeId::new(0);
    let sub = TypeId::new(1);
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
                assert_eq!(
                    f.index,
                    FieldIndex::new(1),
                    "own field keeps its flattened layout index"
                )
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
    let base = TypeId::new(0);
    let sub = TypeId::new(1);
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
    let base = TypeId::new(0);
    let sub = TypeId::new(1);
    p.types.push((
        base,
        class_with_fields("Base", vec![("a", dyn_arr(HirType::I8))]),
    ));
    p.types.push((
        sub,
        class_with_base("Sub", base, vec![("tag", HirType::I64)]),
    ));
    p.push_function(HirFunction {
        name: naming::dtor_of("Sub"),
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
    // The base's destructor is the user's: this run wrote none for it.
    p.push_function(HirFunction {
        name: naming::dtor_of("Base"),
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

/// The stamp must tell a compiler-written destructor from a user-written
/// one: `Synthesised` is what the owned-graph promotion reads to know the
/// dtor is elidable, `UserWritten` that the body may do anything and is
/// never elided.
#[test]
fn test_synth_destructors_stamp_separates_synthesised_from_user_written() {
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

    for id in [owner, hand] {
        let facts = p
            .type_def(id)
            .class_facts()
            .expect("the class carries facts");
        let fid = facts.dtor.function().expect("the class has a destructor");
        assert!(
            matches!(p.functions[fid.index()].kind,
                    HirFunctionKind::Destructor { class, .. } if class == id),
            "the stamped id must name this class's destructor"
        );
    }
    let owner_dtor = p.type_def(owner).class_facts().map(|f| f.dtor);
    assert!(
        matches!(owner_dtor, Some(DtorOrigin::Synthesised(_))),
        "the compiler wrote Owner's destructor"
    );
    assert!(p
        .type_def(owner)
        .class_facts()
        .is_some_and(|f| f.dtor.is_elidable()));
    let hand_dtor = p.type_def(hand).class_facts().map(|f| f.dtor);
    assert!(
        matches!(hand_dtor, Some(DtorOrigin::UserWritten(_))),
        "Hand wrote its own destructor"
    );
    assert!(p
        .type_def(hand)
        .class_facts()
        .is_some_and(|f| !f.dtor.is_elidable()));
}

/// A class the pass leaves without a destructor keeps the default — no
/// destructor to run. Anything else would have codegen call a function the
/// class never got.
#[test]
fn test_synth_destructors_class_without_a_destructor_keeps_the_default() {
    let mut p = HirProgram::new();
    let plain = p.push_type(class_with_fields("Plain", vec![("n", HirType::I32)]));
    run(&mut p);
    assert_eq!(
        p.type_def(plain).class_facts().map(|f| f.dtor),
        Some(DtorOrigin::None)
    );
}

/// The value-type twin of [`class_with_fields`]: a struct with no base and no
/// header, read by the destructor pass the same way.
fn struct_with_fields(name: &str, fields: Vec<(&str, HirType)>) -> HirTypeDef {
    HirTypeDef::Struct {
        name: name.to_string(),
        fields: fields
            .into_iter()
            .map(|(n, ty)| HirField {
                name: n.to_string(),
                ty,
                span: Span::dummy(),
                visibility: Visibility::Public,
            })
            .collect(),
        traits: Vec::new(),
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: Span::dummy(),
    }
}

/// Cleanup runs last-declared first, mirroring scope exit: the later field is
/// released before the earlier one. A forward walk would free `a` first.
#[test]
fn test_run_two_owned_fields_release_in_reverse_declaration_order() {
    let mut p = HirProgram::new();
    let cid = TypeId::new(0);
    p.types.push((
        cid,
        class_with_fields(
            "Pair",
            vec![("a", dyn_arr(HirType::I8)), ("b", dyn_arr(HirType::I8))],
        ),
    ));
    run(&mut p);
    let released: Vec<_> = dtor_of_class(&p, cid)
        .body
        .stmts
        .iter()
        .map(|stmt| match &stmt.kind {
            HirStmtKind::FreeArray { ptr, .. } => match &ptr.kind {
                HirExprKind::Field(f) => f.index,
                other => panic!("expected a field receiver, got {other:?}"),
            },
            other => panic!("expected FreeArray, got {other:?}"),
        })
        .collect();
    assert_eq!(
        released,
        [FieldIndex::new(1), FieldIndex::new(0)],
        "the later field is released first"
    );
}

/// A struct is a value, but a field can hold an allocation that only the struct
/// going out of scope makes unreachable, so an owning struct gets a destructor.
#[test]
fn test_run_struct_with_an_owned_array_field_gets_a_destructor() {
    let mut p = HirProgram::new();
    let sid = TypeId::new(0);
    p.types.push((
        sid,
        struct_with_fields("Cell", vec![("data", dyn_arr(HirType::I8))]),
    ));
    run(&mut p);
    assert_eq!(
        count_dtors(&p, sid),
        1,
        "a struct holding an owned array needs a destructor"
    );
}

#[test]
fn test_run_pod_struct_gets_no_destructor() {
    let mut p = HirProgram::new();
    let sid = TypeId::new(0);
    p.types.push((
        sid,
        struct_with_fields("Point", vec![("x", HirType::I64), ("y", HirType::I64)]),
    ));
    run(&mut p);
    assert_eq!(count_dtors(&p, sid), 0, "a struct of scalars owns nothing");
}

/// A generic template is never a value; only its instantiations are, so the raw
/// template gets no destructor even with an owned field.
#[test]
fn test_run_generic_template_class_gets_no_destructor() {
    let mut p = HirProgram::new();
    let cid = TypeId::new(0);
    let mut def = class_with_fields("Box", vec![("data", dyn_arr(HirType::I8))]);
    if let HirTypeDef::Class { type_params, .. } = &mut def {
        type_params.push("T".to_string());
    }
    p.types.push((cid, def));
    run(&mut p);
    assert_eq!(
        count_dtors(&p, cid),
        0,
        "a template has no destructor of its own"
    );
}

/// A subclass chains to its nearest ancestor with a destructor, not the furthest.
/// The middle class owns nothing, but its base has a destructor, so it receives a
/// chain-only one and the chain passes through it.
#[test]
fn test_run_subclass_chains_to_the_nearest_ancestor_with_a_destructor() {
    let mut p = HirProgram::new();
    let base = TypeId::new(0);
    let mid = TypeId::new(1);
    let sub = TypeId::new(2);
    p.types.push((
        base,
        class_with_fields("Base", vec![("a", dyn_arr(HirType::I8))]),
    ));
    p.types
        .push((mid, class_with_base("Mid", base, vec![("n", HirType::I64)])));
    p.types.push((
        sub,
        class_with_base("Sub", mid, vec![("b", dyn_arr(HirType::I8))]),
    ));
    run(&mut p);
    let dtor = dtor_of_class(&p, sub);
    assert!(
        matches!(
            dtor.body.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::StackDtor { class, .. }) if *class == mid
        ),
        "the tail call names the nearest destructor-bearing ancestor, Mid"
    );
}

/// A base with no destructor leaves nothing to chain to, so a subclass destructor
/// releases only its own fields and carries no tail call.
#[test]
fn test_run_subclass_of_a_pod_base_has_no_chain_statement() {
    let mut p = HirProgram::new();
    let base = TypeId::new(0);
    let sub = TypeId::new(1);
    p.types
        .push((base, class_with_fields("Base", vec![("n", HirType::I64)])));
    p.types.push((
        sub,
        class_with_base(
            "Sub",
            base,
            vec![("n", HirType::I64), ("b", dyn_arr(HirType::I8))],
        ),
    ));
    run(&mut p);
    let dtor = dtor_of_class(&p, sub);
    assert_eq!(dtor.body.stmts.len(), 1, "only the own field is released");
    assert!(
        !dtor
            .body
            .stmts
            .iter()
            .any(|s| matches!(s.kind, HirStmtKind::StackDtor { .. })),
        "the base's destructor would release nothing"
    );
}

/// A struct holding a destructor-bearing struct by value owns what the inner one
/// releases, so it gets a destructor that releases the held value.
#[test]
fn test_run_struct_holding_an_owning_struct_by_value_gets_a_destructor() {
    let mut p = HirProgram::new();
    let inner = TypeId::new(0);
    let outer = TypeId::new(1);
    p.types.push((
        inner,
        struct_with_fields("Inner", vec![("buf", dyn_arr(HirType::I8))]),
    ));
    p.types.push((
        outer,
        struct_with_fields("Outer", vec![("inner", HirType::User(inner))]),
    ));
    run(&mut p);
    assert_eq!(count_dtors(&p, inner), 1, "Inner owns its array");
    assert_eq!(count_dtors(&p, outer), 1, "Outer holds an owning value");
    assert_eq!(
        dtor_of_class(&p, outer).body.stmts.len(),
        1,
        "one release for the held value"
    );
}

/// A class holding an owning enum gets the teardown of it as a candidate in its
/// plan: the field plan solved late, not the synthesiser, decides which stay.
#[test]
fn test_plans_write_every_owning_enum_field_as_a_candidate() {
    let enum_id = TypeId::new(0);
    let holder = TypeId::new(1);
    let types = vec![
        (
            enum_id,
            HirTypeDef::Enum {
                name: "Slot".into(),
                backing: HirType::I32,
                variants: vec![axle_hir::program::HirEnumVariant {
                    name: "Full".into(),
                    fields: vec![HirType::String],
                    discriminant: 0,
                    span: Span::dummy(),
                }],
                traits: Vec::new(),
                methods: Vec::new(),
                span: Span::dummy(),
            },
        ),
        (
            holder,
            class_with_fields("Holder", vec![("slot", HirType::User(enum_id))]),
        ),
    ];
    let mut program = HirProgram::new();
    program.types = types;
    let teardowns = TeardownSet::of(&program, &HashSet::new());
    let facts = DtorFacts {
        teardowns: &teardowns,
        fields: teardowns.fields_of(&program),
        crates: &ClassCrates::of(&program),
    };
    let plans = facts.plans();
    let [plan] = plans.as_slice() else {
        panic!("one type owns something, not {}", plans.len());
    };
    assert_eq!(plan.class_id, holder);
    assert_eq!(plan.owned.len(), 1);
    assert!(plan.owned[0].cleanup.is_enum());
}

/// A dependency's class keeps its crate on the destructor sema writes for it: the symbol
/// is mangled with it, and another crate would call a name that does not exist.
#[test]
fn test_run_a_synthesised_destructor_keeps_the_crate_of_its_class() {
    let dependency = CrateId::new(3);
    let from_a_dependency = TypeId::new(0);
    let with_no_function = TypeId::new(1);
    let buffer = || HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    };
    let mut program = HirProgram::new();
    for (class, name) in [(from_a_dependency, "Theirs"), (with_no_function, "Bare")] {
        let def = class_with_fields(name, vec![("data", buffer())]);
        program.types.push((class, def));
    }
    program.push_function(HirFunction {
        name: "size".into(),
        kind: HirFunctionKind::Method {
            class: from_a_dependency,
            self_param: ParamId::new(0),
        },
        crate_id: dependency,
        ..Default::default()
    });

    run(&mut program);

    let crate_of_destructor = |class| {
        let mut functions = program.functions.iter();
        let destructor = functions.find(|f| f.kind.destructor_class() == Some(class));
        destructor.map(|f| f.crate_id)
    };
    assert_eq!(crate_of_destructor(from_a_dependency), Some(dependency));
    assert_eq!(crate_of_destructor(with_no_function), Some(CrateId::ROOT));
}
