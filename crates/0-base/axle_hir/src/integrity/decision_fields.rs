//! The decision fields an expression carries — enumerated once, for everyone.
//!
//! # Pipeline role
//!
//! Sema decides and stamps; codegen reads and never re-derives (CONV-001). The
//! set of *stamped fields* is therefore a contract, and more than one consumer
//! needs to walk it: the annotated HIR dump renders them, and the schedule
//! observer hashes them to tell whether a pass changed anything a later stage
//! reads.
//!
//! Those consumers live in different crates, and enumerating the fields
//! separately in each is not merely duplication — it is a silent failure mode
//! with a direction. A field added to the dump but missed by the fingerprint
//! makes the observer report "this pass changed nothing" about a pass that
//! changed exactly that field, which is a wrong answer wearing the shape of a
//! right one. One enumeration, and a new field reaches every consumer at once.
//!
//! This covers the decisions stamped on an **expression**. The three other
//! levels a decision can be stamped at — a local, a function, and a
//! program-level side table such as [`crate::program::HirProgram::discharged_faults`] —
//! are enumerated by [`super::hash_program`], for the same reason and
//! against the same failure.
//!
//! # Shape
//!
//! A callback rather than a returned collection: the fingerprint runs this over
//! the whole program once per scheduled pass, and a `Vec` per node would be
//! allocation the consumer never keeps.
//!
//! # Assignment targets
//!
//! A write site carries a stamped verdict of its own — the bounds policy, the
//! element-count source, the index signedness, the bytes the store may claim —
//! on [`HirLValue`] rather than on an expression, and a `HirLValue` is a shape
//! the walker never visits. `lvalue_fields` reaches it through the payload, so
//! a pass that changes only the write side of an `arr[i] = v` is visible.

use crate::expr::{HirExpr, HirExprKind, HirLValue};

/// One stamped decision on one node.
pub struct Field {
    /// Short name, as the annotated dump prints it.
    pub name: &'static str,
    /// The verdict itself.
    pub value: String,
    /// `[Pass: Reason]` when the field is [`Stamped`](axle_hir_core::stamp::Stamped), `None`
    /// for a bare field. The absence is information: it says the decision has
    /// no attributable proof, not that none was made.
    pub provenance: Option<String>,
}

impl Field {
    fn bare(name: &'static str, value: String) -> Self {
        Field {
            name,
            value,
            provenance: None,
        }
    }
}

/// A [`Stamped`](axle_hir_core::stamp::Stamped) decision — the value, and who concluded it.
///
/// The provenance is part of the answer, not a footnote: two passes proving the
/// same value from different premises are two different states of the program.
fn stamped<T: std::fmt::Debug>(name: &'static str, s: &axle_hir_core::stamp::Stamped<T>) -> Field {
    Field {
        name,
        value: format!("{:?}", s.value),
        provenance: s.provenance(),
    }
}

/// The decisions an assignment target carries.
///
/// A write site is stamped separately from the read site — its bounds policy,
/// count source, index signedness and byte claim are proved against the store,
/// not against a load — and the target is a [`HirLValue`], which no expression
/// walk visits.
fn lvalue_fields(target: &HirLValue, f: &mut impl FnMut(Field)) {
    match target {
        HirLValue::Field { bytes, .. } => f(Field::bare("bytes", format!("{bytes:?}"))),
        HirLValue::Index {
            idx_signedness,
            check,
            len_source,
            bytes,
            ..
        } => {
            f(stamped("check", check));
            f(Field::bare("len", format!("{len_source:?}")));
            f(Field::bare("idx", format!("{idx_signedness:?}")));
            f(Field::bare("bytes", format!("{bytes:?}")));
        }
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
    }
}

/// Call `f` once per decision field `expr` carries, in a stable order.
///
/// Only the node's own fields — descent belongs to the caller, which knows
/// whether it wants one node, a statement, or the program.
pub fn for_each(expr: &HirExpr, mut f: impl FnMut(Field)) {
    match &expr.kind {
        // ── bounds and place reads ──────────────────────────────────────────
        HirExprKind::Index(i) => {
            f(stamped("check", &i.check));
            f(Field::bare("len", format!("{:?}", i.len_source)));
            f(Field::bare("idx", format!("{:?}", i.idx_signedness)));
            f(Field::bare("bytes", format!("{:?}", i.bytes)));
        }
        HirExprKind::ArrayLen(l) => f(Field::bare("len", format!("{:?}", l.len_source))),
        HirExprKind::Field(x) | HirExprKind::SafeField(x) => {
            // Both are the load a `!nonnull` / `!dereferenceable` may be
            // attached to, and both read bytes an alias tag describes.
            f(Field::bare("load", format!("{:?}", x.load_attrs)));
            f(Field::bare("bytes", format!("{:?}", x.bytes)));
            f(Field::bare("receiver", format!("{:?}", x.receiver_storage)));
        }

        // The presence of the node *is* the decision; it carries no field a
        // later pass could change without minting or removing the node itself.
        HirExprKind::Prefetch(_) => {}
        HirExprKind::Assign(a) => lvalue_fields(&a.target, &mut f),
        HirExprKind::Compound(a) => lvalue_fields(&a.target, &mut f),
        HirExprKind::IncDec(a) => lvalue_fields(&a.target, &mut f),

        // ── instruction selection ───────────────────────────────────────────
        HirExprKind::Cast(c) => {
            f(stamped("narrowing_fit", &c.narrowing_fit));
            f(Field::bare("signed", format!("{:?}", c.signedness)));
        }
        HirExprKind::ArithBinary(b) => {
            f(Field::bare("signed", format!("{:?}", b.signedness)));
            f(Field::bare(
                "overflow",
                format!("{:?}", b.exactness.meaning),
            ));
            f(stamped("arith_fit", &b.exactness.fit));
            if let Some(div) = &b.div {
                f(stamped("div_guard", &div.guard));
                f(stamped("div_lhs", &div.lhs_range));
                f(stamped("div_rhs", &div.rhs_range));
            }
        }
        HirExprKind::CmpBinary(c) => f(Field::bare("signed", format!("{:?}", c.signedness))),
        HirExprKind::BitBinary(b) => f(Field::bare("signed", format!("{:?}", b.signedness))),
        HirExprKind::RangeBinary(r) => f(Field::bare("signed", format!("{:?}", r.signedness))),

        // ── overflow and null shape ─────────────────────────────────────────
        HirExprKind::NullCoalesce(n) => f(Field::bare("branchless", format!("{}", n.branchless))),
        HirExprKind::Call(c) => {
            f(Field::bare("tail", format!("{:?}", c.effect.tail_position)));
            f(Field::bare(
                "preserves_caller_locals",
                format!("{}", c.effect.preserves_caller_locals),
            ));
            f(Field::bare(
                "caller_buffers",
                format!("{:?}", c.effect.caller_buffers()),
            ));
            f(Field::bare(
                "buffer_bytes",
                format!("{:?}", c.effect.buffer_bytes),
            ));
            f(Field::bare("returns", format!("{:?}", c.effect.returns)));
            if let Some(site) = c.effect.site.as_ref() {
                // The per-argument bounds, positionally: a change here is a
                // change to what the `assume` at this site announces.
                for (index, range) in site.arg_ranges.iter().enumerate() {
                    f(Field::bare("arg_range", format!("#{index} {range:?}")));
                }
                for (index, source) in site.read_only_arg_sources.iter().enumerate() {
                    f(Field::bare(
                        "read_only_arg_source",
                        format!("#{index} {source:?}"),
                    ));
                }
                if !site.unwind_cleanups.stmts.is_empty() {
                    f(Field::bare(
                        "unwind",
                        format!("{:?}", site.unwind_cleanups.stmts),
                    ));
                }
            }
        }
        HirExprKind::RefcountInc {
            atomicity,
            nullability,
            ..
        }
        | HirExprKind::RefcountDec {
            atomicity,
            nullability,
            ..
        } => {
            f(Field::bare("atomicity", format!("{atomicity:?}")));
            f(Field::bare("nullability", format!("{nullability:?}")));
        }
        HirExprKind::TryUnwrapShared(u) => {
            f(Field::bare("nullability", format!("{:?}", u.nullability)));
        }

        // ── allocation ──────────────────────────────────────────────────────
        HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) | HirExprKind::StackAlloc(a) => {
            f(Field::bare("alloc", format!("{:?}", a.strategy)));
            f(Field::bare("ctor", format!("{:?}", a.ctor)));
            f(Field::bare("escape", format!("{:?}", a.escape)));
            f(Field::bare("unwind", format!("{:?}", a.unwind.cleanups())));
            f(Field::bare(
                "abandoned",
                format!("{:?}", a.unwind.replay().abandoned),
            ));
        }
        HirExprKind::ArenaAlloc(a) => {
            f(Field::bare("alloc", format!("{:?}", a.strategy)));
            f(Field::bare("ctor", format!("{:?}", a.ctor)));
            f(Field::bare("finalizer", format!("{:?}", a.finalizer)));
            f(Field::bare("unwind", format!("{:?}", a.unwind.cleanups())));
        }
        HirExprKind::NewArray(m) => {
            f(Field::bare("alloc", format!("{:?}", m.strategy)));
            f(Field::bare(
                "count_check",
                format!("{:?}", m.count_proof.check),
            ));
            f(Field::bare(
                "count_ceiling",
                format!("{:?}", m.count_proof.ceiling),
            ));
            f(Field::bare("data_init", format!("{:?}", m.data_init)));
            f(Field::bare("supersedes", format!("{:?}", m.supersedes)));
            f(Field::bare("confinement", format!("{:?}", m.confinement)));
        }
        HirExprKind::HeapArrayInit { strategy, .. } => {
            f(Field::bare("alloc", format!("{strategy:?}")));
        }
        HirExprKind::ArrayRepeat {
            strategy,
            fill_byte,
            headered,
            fill_elision,
            count_proof,
            ..
        } => {
            f(Field::bare("alloc", format!("{strategy:?}")));
            f(Field::bare("fill", format!("{fill_byte:?}")));
            f(Field::bare("headered", format!("{headered}")));
            f(Field::bare(
                "uninit",
                format!("{}", fill_elision.is_elided()),
            ));
            f(Field::bare(
                "count_check",
                format!("{:?}", count_proof.check),
            ));
            f(Field::bare(
                "count_ceiling",
                format!("{:?}", count_proof.ceiling),
            ));
        }
        HirExprKind::ArrayConcat {
            strategy,
            copy_inc,
            atomicity,
            ..
        } => {
            f(Field::bare("alloc", format!("{strategy:?}")));
            f(Field::bare("copy_inc", format!("{copy_inc:?}")));
            f(Field::bare("atomicity", format!("{atomicity:?}")));
        }

        // ── concurrency ─────────────────────────────────────────────────────
        HirExprKind::Await(a) => {
            f(Field::bare("unwind", format!("{:?}", a.unwind.cleanups())));
        }
        HirExprKind::AwaitTimeout(a) => {
            f(Field::bare("unwind", format!("{:?}", a.unwind.cleanups())));
        }
        HirExprKind::Spawn(s) => {
            f(Field::bare("runtime", format!("{:?}", s.runtime)));
            f(Field::bare("result", format!("{:?}", s.result)));
            f(Field::bare("unwind", format!("{:?}", s.unwind.cleanups())));
        }
        HirExprKind::JoinCreate(j) => f(Field::bare("elem_drop", format!("{:?}", j.elem_drop))),
        HirExprKind::Closure(c) => {
            f(Field::bare("tier", format!("{:?}", c.env_tier)));
            f(Field::bare("escape", format!("{:?}", c.escape)));
        }

        // Enumerated, not wildcarded: this is the stamped-field contract, so a new
        // expression kind that carries a decision must break this match until
        // someone says what it decides — a `_` would let it compile and report
        // nothing, the observer blind to the pass that writes it.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::LogicBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::ShareOwned(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::{ArithOp, CastKind};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        AccessBytes, CallReturn, DiscardedRelease, HirLenSource, IndexSignedness, NarrowingFit,
        ProvenRange, SlotDropKind, SpawnResult, SpawnRuntime,
    };

    use super::{for_each, Field};
    use crate::expr::{
        CallEffect, HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCastExpr,
        HirExpr, HirExprKind, HirFieldExpr, HirLValue, HirNullCoalesce, HirSpawn,
    };
    use crate::stmt::{HirStmt, HirStmtKind};

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), HirType::Unit, kind)
    }

    /// A literal operand. The tests read the decisions a node reports, never
    /// the value it computes, so the literal's content is irrelevant.
    fn int_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        )
    }

    fn fields_of(expr: &HirExpr) -> Vec<Field> {
        let mut seen = Vec::new();
        for_each(expr, |field| seen.push(field));
        seen
    }

    fn names_of(fields: &[Field]) -> Vec<&'static str> {
        fields.iter().map(|field| field.name).collect()
    }

    fn value_of<'a>(fields: &'a [Field], name: &str) -> Option<&'a str> {
        fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| field.value.as_str())
    }

    fn call_expr(effect: CallEffect) -> HirExpr {
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect,
        }))
    }

    fn cast_expr(narrowing_fit: Stamped<NarrowingFit>) -> HirExpr {
        node(HirExprKind::Cast(HirCastExpr {
            expr: Box::new(int_expr()),
            to: HirType::I8,
            kind: CastKind::IntTruncation,
            narrowing_fit,
            signedness: Default::default(),
        }))
    }

    fn arith_expr(op: ArithOp) -> HirArithBinary {
        HirArithBinary {
            op,
            lhs: Box::new(int_expr()),
            rhs: Box::new(int_expr()),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }
    }

    /// A node with nothing stamped on it yields nothing — the enumeration is
    /// the decisions, not the shapes.
    ///
    /// The stamped cases are covered where a real front end produces them
    /// (the `decisions` renderer under `axle_hir::pretty`): hand-building an indexed
    /// read here would only prove this file agrees with a model of sema, which
    /// is the failure mode the corpus exists to catch.
    #[test]
    fn test_for_each_undecided_node_yields_nothing() {
        let e = HirExpr {
            id: HirNodeId::new(1),
            kind: HirExprKind::IntLiteral(7),
            ty: HirType::I64,
            span: Span::dummy(),
        };
        let mut seen = 0;
        for_each(&e, |_| seen += 1);
        assert_eq!(seen, 0);
    }

    /// A launch carries three stamps codegen reads — its runtime door, its
    /// result's fate and its unwind edge — so a pass that changes any of them
    /// is visible to the dump and the fingerprint alike.
    #[test]
    fn test_for_each_spawn_yields_its_runtime_result_and_unwind() {
        let call = HirExpr {
            id: HirNodeId::new(1),
            kind: HirExprKind::IntLiteral(7),
            ty: HirType::I64,
            span: Span::dummy(),
        };
        let mut spawn = HirSpawn::launch(Box::new(call), SpawnRuntime::OsThread);
        spawn.set_result(SpawnResult::Discarded(Some(DiscardedRelease::Slot(
            SlotDropKind::String,
        ))));
        let e = HirExpr {
            id: HirNodeId::new(2),
            kind: HirExprKind::Spawn(spawn),
            ty: HirType::Unit,
            span: Span::dummy(),
        };
        let mut seen = Vec::new();
        for_each(&e, |field| seen.push((field.name, field.value)));
        let names: Vec<&str> = seen.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["runtime", "result", "unwind"]);
        assert!(
            seen.iter().any(|(_, value)| value.contains("String")),
            "the stamped release is part of the answer: {seen:?}"
        );
    }

    /// The bare call facts come in a fixed order and carry no provenance: none
    /// of them is a stamp a pass made under a named rule.
    #[test]
    fn test_for_each_default_call_reports_its_five_bare_facts_in_order() {
        let fields = fields_of(&call_expr(CallEffect::default()));
        assert_eq!(
            names_of(&fields),
            [
                "tail",
                "preserves_caller_locals",
                "caller_buffers",
                "buffer_bytes",
                "returns"
            ]
        );
        assert!(fields.iter().all(|field| field.provenance.is_none()));
    }

    #[test]
    fn test_for_each_call_that_never_returns_reports_the_stamp() {
        let mut effect = CallEffect::default();
        effect.set_returns(CallReturn::NeverReturns);
        let fields = fields_of(&call_expr(effect));
        assert_eq!(value_of(&fields, "returns"), Some("NeverReturns"));
    }

    /// Each argument's proven range is listed by position, so a change to any
    /// one of them shows up in the dump and the fingerprint alike.
    #[test]
    fn test_for_each_call_reports_one_arg_range_per_argument_in_order() {
        let mut effect = CallEffect::default();
        effect.site_mut().arg_ranges = vec![ProvenRange::Unknown, ProvenRange::Unknown];
        let fields = fields_of(&call_expr(effect));
        let ranges: Vec<&str> = fields
            .iter()
            .filter(|field| field.name == "arg_range")
            .map(|field| field.value.as_str())
            .collect();
        assert_eq!(ranges, ["#0 Unknown", "#1 Unknown"]);
    }

    /// Unwind cleanups are reported only when the call has some to replay, so
    /// an empty list does not show up as a decision.
    #[test]
    fn test_for_each_call_reports_unwind_only_when_it_replays_cleanups() {
        let bare = fields_of(&call_expr(CallEffect::default()));
        assert!(bare.iter().all(|field| field.name != "unwind"));

        let mut effect = CallEffect::default();
        effect
            .site_mut()
            .unwind_cleanups
            .stmts
            .push(HirStmt::new(HirStmtKind::Break, Span::dummy()));
        let fields = fields_of(&call_expr(effect));
        assert!(fields.iter().any(|field| field.name == "unwind"));
    }

    /// The fit carries the pass and the rule that proved it, because two passes
    /// proving one value from different premises are two different states.
    #[test]
    fn test_for_each_cast_reports_its_narrowing_fit_with_the_proof_behind_it() {
        let fit = Stamped::new(
            NarrowingFit::SignedValue,
            PassId::Relational,
            Reason::ContainerWidthBound,
        );
        let fields = fields_of(&cast_expr(fit));
        assert_eq!(value_of(&fields, "narrowing_fit"), Some("SignedValue"));
        let narrowing = fields.iter().find(|field| field.name == "narrowing_fit");
        assert_eq!(
            narrowing.and_then(|field| field.provenance.as_deref()),
            Some("[Relational: ContainerWidthBound]")
        );
    }

    /// An unrevisited fit has no provenance, so the dump stays silent about the
    /// common case instead of attributing a default to a pass.
    #[test]
    fn test_for_each_cast_unrevisited_fit_has_no_provenance() {
        let fields = fields_of(&cast_expr(Stamped::conservative(NarrowingFit::Unknown)));
        let narrowing = fields
            .iter()
            .find(|field| field.name == "narrowing_fit")
            .expect("a cast always reports its narrowing fit");
        assert_eq!(narrowing.value, "Unknown");
        assert!(narrowing.provenance.is_none());
    }

    #[test]
    fn test_for_each_addition_without_a_division_plan_reports_no_division_fields() {
        let fields = fields_of(&node(HirExprKind::ArithBinary(arith_expr(ArithOp::Add))));
        assert_eq!(names_of(&fields), ["signed", "overflow", "arith_fit"]);
    }

    /// A division carries the guard and both operand ranges beyond the
    /// operation's own signedness and overflow verdict.
    #[test]
    fn test_for_each_division_reports_its_guard_and_both_operand_ranges() {
        let mut division = arith_expr(ArithOp::Div);
        division.div_mut();
        let fields = fields_of(&node(HirExprKind::ArithBinary(division)));
        assert_eq!(
            names_of(&fields),
            [
                "signed",
                "overflow",
                "arith_fit",
                "div_guard",
                "div_lhs",
                "div_rhs"
            ]
        );
        assert_eq!(value_of(&fields, "div_guard"), Some("Checked"));
    }

    #[test]
    fn test_for_each_field_read_reports_its_load_its_bytes_and_its_receiver() {
        let field = HirFieldExpr::new(Box::new(int_expr()), FieldIndex::new(0), TypeId::new(1));
        let fields = fields_of(&node(HirExprKind::Field(field)));
        assert_eq!(names_of(&fields), ["load", "bytes", "receiver"]);
        assert_eq!(value_of(&fields, "receiver"), Some("Value"));
    }

    /// The write side of `arr[i] = v` carries its own decisions, proved against
    /// the store, so its four fields come from the target and not the read.
    #[test]
    fn test_for_each_index_assignment_reports_the_write_sides_decisions() {
        let target = HirLValue::Index {
            receiver: Box::new(int_expr()),
            idx: Box::new(int_expr()),
            idx_signedness: IndexSignedness::default(),
            check: Default::default(),
            len_source: HirLenSource::default(),
            bytes: AccessBytes::default(),
        };
        let assign = node(HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(int_expr()),
        }));
        let fields = fields_of(&assign);
        assert_eq!(names_of(&fields), ["check", "len", "idx", "bytes"]);
        assert_eq!(value_of(&fields, "check"), Some("Checked"));
    }

    #[test]
    fn test_for_each_assignment_to_a_local_reports_nothing() {
        let assign = node(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(0)),
            value: Box::new(int_expr()),
        }));
        assert!(fields_of(&assign).is_empty());
    }

    #[test]
    fn test_for_each_null_coalesce_reports_the_branchless_choice() {
        let coalesce = HirNullCoalesce {
            lhs: Box::new(int_expr()),
            rhs: Box::new(int_expr()),
            branchless: true,
        };
        let fields = fields_of(&node(HirExprKind::NullCoalesce(coalesce)));
        assert_eq!(names_of(&fields), ["branchless"]);
        assert_eq!(value_of(&fields, "branchless"), Some("true"));
    }
}
