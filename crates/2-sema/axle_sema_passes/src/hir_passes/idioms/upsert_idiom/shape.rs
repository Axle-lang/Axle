//! Whether a container's three addressed methods have the shape the rewrite
//! calls them with.
//!
//! A role says *which* method plays a part. It says nothing about that method's
//! signature, and the rewrite does not ask — it emits `probe(recv, key)`,
//! `slot_read(recv, slot, default)` and `slot_write(recv, slot, value)` because
//! that is the shape it was written against. Those three calls are **synthesised**
//! here, so nothing has type-checked them; `lookup` and `insert` are the user's
//! own calls, already checked where they were written.
//!
//! Two things go wrong when the assumption is unstated:
//!
//! | Declared | Emitted | Result without this check |
//! |---|---|---|
//! | `store(self, slot)` | three arguments | `Incorrect number of arguments passed to called function!` — LLVM verification, no span, at the end of the build |
//! | `store(self, value, slot)` | `(recv, slot, value)` | the two are bound the wrong way round; with `V = i64` the types agree and the program silently computes the wrong answer |
//! | `probe(self, key) ! Foo` | the same call with an empty effect | an uncovered throw site the source never had: `lookup` did not declare `Foo`, so a correct program is refused E0005 after the fusion |
//!
//! All three are refusals rather than diagnostics: a container the rewrite
//! cannot call is left alone, exactly like one that declared nothing, and the
//! source keeps its two probes.
//!
//! # Which parameter holds the slot
//!
//! Arity and types settle the first row. They cannot settle the second — a map
//! from `i64` to `i64` has the same two types either way round — and no name is
//! read here, by design. So the answer comes from the body: the slot is the
//! parameter the method **indexes with**. A `slot_read` / `slot_write` may use
//! parameter 1 in an index position and no other, and must use it at least once.
//! `self.values[slot] = value` says which one `slot` is without being asked.

use axle_hir_core::ids::{FunctionId, MethodId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::MapUpsertOps;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// The parameter the slot is passed in — position 0 is the receiver.
const SLOT_PARAM: usize = 1;

/// Whether the rewrite can call this container's methods as it emits them.
pub(super) fn is_callable(
    program: &HirProgram,
    methods: &[FunctionId],
    ops: &MapUpsertOps,
) -> bool {
    let of = |slot: MethodId| {
        methods
            .get(slot.index())
            .and_then(|fid| program.try_function(*fid))
    };
    let (Some(probe), Some(read), Some(write), Some(lookup)) = (
        of(ops.locate),
        of(ops.value_at),
        of(ops.set_value_at),
        of(ops.lookup),
    ) else {
        return false;
    };

    // The key and value types the rewrite will hand these methods come from the
    // user's own `lookup` call, so they are named relative to it rather than
    // guessed: whatever `lookup` takes and answers is what the three must accept.
    let (Some(key_ty), Some(value_ty)) = (param_ty(lookup, 1), Some(&lookup.return_type)) else {
        return false;
    };

    // `lookup` and `insert` are the calls the program already paid for; the
    // three emitted roles must declare nothing.
    let emitted_declares_nothing =
        probe.throws.is_empty() && read.throws.is_empty() && write.throws.is_empty();

    arity(probe, 2)
        && emitted_declares_nothing
        && arity(read, 3)
        && arity(write, 3)
        && probe.return_type == HirType::I64
        && param_ty(probe, 1) == Some(key_ty)
        && param_ty(read, SLOT_PARAM) == Some(&HirType::I64)
        && param_ty(read, 2) == Some(value_ty)
        && read.return_type == *value_ty
        && param_ty(write, SLOT_PARAM) == Some(&HirType::I64)
        && param_ty(write, 2) == Some(value_ty)
        && write.return_type == HirType::Unit
        && indexes_with_the_slot_only(read)
        && indexes_with_the_slot_only(write)
}

/// Whether `f` takes exactly `n` parameters, receiver included.
fn arity(f: &HirFunction, n: usize) -> bool {
    f.params.len() == n
}

/// The declared type of `f`'s parameter at `at`.
fn param_ty(f: &HirFunction, at: usize) -> Option<&HirType> {
    f.params.get(at).map(|p| &p.ty)
}

/// Whether every index in `f`'s body that names a parameter names the slot one,
/// and at least one does.
///
/// The second half is what makes it a recognition rather than a formality: a
/// body that indexes with no parameter at all has not shown where its slot goes,
/// so nothing here knows the rewrite would hand it over correctly.
fn indexes_with_the_slot_only(f: &HirFunction) -> bool {
    let mut scan = IndexParams {
        uses_slot: false,
        uses_other: false,
    };
    walk_hir_block(&mut scan, &f.body);
    scan.uses_slot && !scan.uses_other
}

/// Records which parameters appear in an index position.
struct IndexParams {
    uses_slot: bool,
    uses_other: bool,
}

impl IndexParams {
    /// Note every parameter `idx` reads. An index built out of the slot
    /// (`slot + 1`) still names it, and one built out of another parameter still
    /// names that one, so the walk answers for a computed index as well.
    fn note(&mut self, idx: &HirExpr) {
        let mut named = Params { seen: Vec::new() };
        named.visit_expr(idx);
        for id in named.seen {
            if id.index() == SLOT_PARAM {
                self.uses_slot = true;
            } else {
                self.uses_other = true;
            }
        }
    }

    /// The index of a write target, when the target is an element.
    fn note_target(&mut self, target: &HirLValue) {
        if let HirLValue::Index { idx, .. } = target {
            self.note(idx);
        }
    }
}

impl HirVisit for IndexParams {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(i) => self.note(&i.idx),
            HirExprKind::Assign(a) => self.note_target(&a.target),
            HirExprKind::Compound(c) => self.note_target(&c.target),
            HirExprKind::IncDec(i) => self.note_target(&i.target),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The parameters one expression reads.
struct Params {
    seen: Vec<ParamId>,
}

impl HirVisit for Params {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            self.seen.push(*id);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::HirIndexExpr;
    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn ex(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn param_read(i: u32) -> HirExpr {
        ex(HirType::I64, HirExprKind::Param(ParamId::new(i)))
    }

    fn p(name: &str, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: name.into(),
            ty,
            ownership: Default::default(),
            span: sp(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            abi_attrs: Default::default(),
            slot_class: Default::default(),
            ..Default::default()
        }
    }

    /// `return self.field#0[<idx>];` — the element read a `slot_read` is.
    fn reads_element_at(idx: HirExpr) -> HirStmt {
        let arr = ex(
            HirType::I64,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                receiver: Box::new(ex(HirType::Unit, HirExprKind::SelfExpr)),
                index: FieldIndex::new(0),
                origin: TypeId::new(1),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let read = ex(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(arr),
                idx: Box::new(idx),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        );
        HirStmt::new(HirStmtKind::Return(Some(read)), sp())
    }

    fn func(id: u32, params: Vec<HirParameter>, ret: HirType, body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            params,
            return_type: ret,
            body: HirBlock::new(body, sp()),
            ..Default::default()
        }
    }

    /// The four methods the check reads, in the shape it expects: a map from
    /// `i64` keys to `i64` values, indexing with parameter 1.
    fn well_formed() -> Vec<HirFunction> {
        vec![
            // 0 — lookup(self, key: i64, default: i64) : i64
            func(
                0,
                vec![
                    p("self", HirType::Unit),
                    p("key", HirType::I64),
                    p("default", HirType::I64),
                ],
                HirType::I64,
                vec![],
            ),
            // 1 — insert, never inspected by this check
            func(1, vec![p("self", HirType::Unit)], HirType::Unit, vec![]),
            // 2 — probe(self, key: i64) : i64
            func(
                2,
                vec![p("self", HirType::Unit), p("key", HirType::I64)],
                HirType::I64,
                vec![],
            ),
            // 3 — slot_read(self, slot: i64, default: i64) : i64
            func(
                3,
                vec![
                    p("self", HirType::Unit),
                    p("slot", HirType::I64),
                    p("default", HirType::I64),
                ],
                HirType::I64,
                vec![reads_element_at(param_read(1))],
            ),
            // 4 — slot_write(self, slot: i64, value: i64) : void
            func(
                4,
                vec![
                    p("self", HirType::Unit),
                    p("slot", HirType::I64),
                    p("value", HirType::I64),
                ],
                HirType::Unit,
                vec![reads_element_at(param_read(1))],
            ),
        ]
    }

    fn ops() -> MapUpsertOps {
        MapUpsertOps {
            lookup: MethodId::new(0),
            update: MethodId::new(1),
            locate: MethodId::new(2),
            value_at: MethodId::new(3),
            set_value_at: MethodId::new(4),
        }
    }

    /// Run the check over a container whose method table is `funcs`, in
    /// declaration order.
    fn callable(funcs: Vec<HirFunction>) -> bool {
        let methods: Vec<FunctionId> = funcs.iter().map(|f| f.id).collect();
        let mut program = HirProgram::default();
        program.functions = funcs;
        is_callable(&program, &methods, &ops())
    }

    /// Apply `edit` to method `slot` of the well-formed table, and ask again.
    fn with(slot: usize, edit: impl FnOnce(&mut HirFunction)) -> bool {
        let mut funcs = well_formed();
        edit(&mut funcs[slot]);
        callable(funcs)
    }

    /// The control. Every refusal below is a single edit away from this, so a
    /// check that refused everything would fail here first.
    #[test]
    fn test_shape_a_well_formed_container_is_callable() {
        assert!(callable(well_formed()));
    }

    /// An emitted role that declares an exception makes the synthesised call a
    /// new throw site: the source never called it, so it never paid for the
    /// class. The fusion declines and the source keeps its two probes.
    #[test]
    fn test_shape_an_emitted_role_that_throws_is_refused() {
        let exception = HirType::User(TypeId::new(4));
        for slot in [2, 3, 4] {
            assert!(
                !with(slot, |f| f.throws.push(exception.clone())),
                "method {slot} throws, so the emitted call adds an obligation"
            );
        }
    }

    // ── arity ───────────────────────────────────────────────────────────────

    /// `probe` takes the receiver and the key, and nothing else.
    #[test]
    fn test_shape_a_probe_of_the_wrong_arity_is_refused() {
        assert!(!with(2, |f| f.params.push(p("extra", HirType::I64))));
        assert!(!with(2, |f| {
            f.params.pop();
        }));
    }

    /// `slot_read(recv, slot, default)` — three, emitted as three.
    #[test]
    fn test_shape_a_slot_read_of_the_wrong_arity_is_refused() {
        assert!(!with(3, |f| {
            f.params.pop();
        }));
    }

    /// `slot_write(recv, slot, value)`. One parameter short is the shape that
    /// ends the build in LLVM verification rather than a diagnostic.
    #[test]
    fn test_shape_a_slot_write_of_the_wrong_arity_is_refused() {
        assert!(!with(4, |f| {
            f.params.pop();
        }));
        assert!(!with(4, |f| f.params.push(p("extra", HirType::I64))));
    }

    // ── types, stated relative to the user's own lookup ─────────────────────

    /// The probe answers a slot index; the rewrite binds it as `i64`.
    #[test]
    fn test_shape_a_probe_returning_something_else_is_refused() {
        assert!(!with(2, |f| f.return_type = HirType::I32));
    }

    /// The probe is handed the same key the lookup was.
    #[test]
    fn test_shape_a_probe_taking_a_different_key_type_is_refused() {
        assert!(!with(2, |f| f.params[1].ty = HirType::String));
    }

    /// The slot parameter is the probe's answer, so it is `i64` on both.
    #[test]
    fn test_shape_a_slot_parameter_of_another_type_is_refused() {
        assert!(!with(3, |f| f.params[1].ty = HirType::I32));
        assert!(!with(4, |f| f.params[1].ty = HirType::I32));
    }

    /// `slot_read` is handed the lookup's own default, and answers what the
    /// lookup answers.
    #[test]
    fn test_shape_a_slot_read_disagreeing_with_the_lookup_is_refused() {
        assert!(!with(3, |f| f.params[2].ty = HirType::F64));
        assert!(!with(3, |f| f.return_type = HirType::F64));
    }

    /// `slot_write` is handed the updated value, of the lookup's value type.
    #[test]
    fn test_shape_a_slot_write_taking_another_value_type_is_refused() {
        assert!(!with(4, |f| f.params[2].ty = HirType::F64));
    }

    /// The rewrite emits the write as a statement, so a value it answered would
    /// be dropped on the floor with the call typed `void`.
    #[test]
    fn test_shape_a_slot_write_that_returns_a_value_is_refused() {
        assert!(!with(4, |f| f.return_type = HirType::I64));
    }

    /// Change the *lookup* instead, and the same disagreement is refused from
    /// the other side — the types are relative, not hard-coded.
    #[test]
    fn test_shape_the_types_are_read_off_the_lookup_not_assumed() {
        let mut funcs = well_formed();
        funcs[0].params[1].ty = HirType::String;
        assert!(
            !callable(funcs),
            "a `string`-keyed lookup with an `i64`-keyed probe must be refused"
        );

        let mut both = well_formed();
        both[0].params[1].ty = HirType::String;
        both[2].params[1].ty = HirType::String;
        assert!(
            callable(both),
            "and moving both together must be accepted — nothing here is hard-coded to i64"
        );
    }

    // ── which parameter carries the slot, read off the body ─────────────────

    /// The body indexes with parameter 2 while the rewrite passes the slot in
    /// parameter 1. No type distinguishes them; the body does.
    #[test]
    fn test_shape_a_slot_write_indexing_with_the_wrong_parameter_is_refused() {
        assert!(!with(4, |f| f.body.stmts = vec![reads_element_at(param_read(2))]));
    }

    /// Same question of the read side.
    #[test]
    fn test_shape_a_slot_read_indexing_with_the_wrong_parameter_is_refused() {
        assert!(!with(3, |f| f.body.stmts = vec![reads_element_at(param_read(2))]));
    }

    /// A body that indexes with no parameter at all has not shown where its slot
    /// goes — refused rather than assumed.
    #[test]
    fn test_shape_a_body_that_indexes_with_no_parameter_is_refused() {
        assert!(!with(4, |f| f.body.stmts = vec![reads_element_at(ex(
            HirType::I64,
            HirExprKind::IntLiteral(0)
        ))]));
    }

    /// An empty body indexes nothing either.
    #[test]
    fn test_shape_an_empty_body_is_refused() {
        assert!(!with(4, |f| f.body.stmts = vec![]));
    }

    /// A computed index built from the slot still names it.
    #[test]
    fn test_shape_an_index_computed_from_the_slot_is_accepted() {
        let sum = ex(
            HirType::I64,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(param_read(1)),
                rhs: Box::new(ex(HirType::I64, HirExprKind::IntLiteral(1))),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                div: None,
                exactness: Default::default(),
            }),
        );
        assert!(with(4, |f| f.body.stmts = vec![reads_element_at(sum)]));
    }

    /// And one built from the slot **and** another parameter is refused: the
    /// rule is "parameter 1 and no other", not "parameter 1 somewhere".
    #[test]
    fn test_shape_an_index_mixing_two_parameters_is_refused() {
        let sum = ex(
            HirType::I64,
            HirExprKind::ArithBinary(axle_hir::expr::HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(param_read(1)),
                rhs: Box::new(param_read(2)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                div: None,
                exactness: Default::default(),
            }),
        );
        assert!(!with(4, |f| f.body.stmts = vec![reads_element_at(sum)]));
    }

    /// An index deep inside a loop body is still found.
    #[test]
    fn test_shape_an_index_inside_a_loop_is_found() {
        assert!(with(4, |f| {
            let inner = HirBlock::new(vec![reads_element_at(param_read(1))], sp());
            f.body.stmts = vec![HirStmt::new(
                HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                    condition: ex(HirType::Bool, HirExprKind::BoolLiteral(true)),
                    body: inner,
                    bounds_prechecks: Vec::new(),
                    meta: Default::default(),
                }),
                sp(),
            )];
        }));
    }

    /// A write target's index counts, not only a read's — `self.f[slot] = v` is
    /// the shape `slot_write` actually has.
    #[test]
    fn test_shape_a_write_target_index_names_the_slot() {
        assert!(with(4, |f| {
            let arr = ex(
                HirType::I64,
                HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                    receiver: Box::new(ex(HirType::Unit, HirExprKind::SelfExpr)),
                    index: FieldIndex::new(0),
                    origin: TypeId::new(1),
                    load_attrs: Default::default(),
                    bytes: AccessBytes::default(),
                    receiver_storage: Default::default(),
                }),
            );
            let store = ex(
                HirType::Unit,
                HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(arr),
                        idx: Box::new(param_read(1)),
                        idx_signedness: Default::default(),
                        check: Default::default(),
                        len_source: Default::default(),
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(param_read(2)),
                }),
            );
            f.body.stmts = vec![HirStmt::new(HirStmtKind::Expression(store), sp())];
        }));
    }

    // ── the table itself ────────────────────────────────────────────────────

    /// A slot pointing past the method table answers nothing, and nothing is
    /// not callable.
    #[test]
    fn test_shape_a_slot_out_of_range_is_refused() {
        let funcs = well_formed();
        let methods: Vec<FunctionId> = funcs.iter().map(|f| f.id).collect();
        let mut program = HirProgram::default();
        program.functions = funcs;
        let mut o = ops();
        o.set_value_at = MethodId::new(99);
        assert!(!is_callable(&program, &methods, &o));
    }

    /// An empty method table likewise.
    #[test]
    fn test_shape_an_empty_method_table_is_refused() {
        let program = HirProgram::default();
        assert!(!is_callable(&program, &[], &ops()));
    }

    /// A local written inside the body is not a parameter, so it neither names
    /// the slot nor disqualifies it — only indices decide.
    #[test]
    fn test_shape_a_local_index_is_not_a_parameter() {
        let local = ex(HirType::I64, HirExprKind::Local(LocalId::new(0)));
        assert!(
            !with(4, |f| f.body.stmts = vec![reads_element_at(local)]),
            "no parameter appears in an index, so nothing showed where the slot goes"
        );
    }
}
