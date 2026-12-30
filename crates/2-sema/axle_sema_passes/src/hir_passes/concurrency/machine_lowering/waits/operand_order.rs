//! The operands of an expression in the order they run, and what becomes of one
//! written before a wait.
//!
//! A wait is moved ahead of its statement, so an operand the source evaluates
//! before it is evaluated ahead of it too, under a name of its own.
//!
//! ```text
//! first() + await second   =>   let __op = first();
//!                               let __aw = await second;
//!                               __op + __aw
//! ```
//!
//! Entry: an expression of a machine's body, its releases already filed. Exit:
//! none, both questions only read or lend the tree. A name given here owns
//! nothing: the operand keeps the consumer it had.

use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind, HirLValue};
use axle_hir::query::BindingWrites;

use axle_sema_facts::place::addr_taken::AddressTaken;

/// What an operand needs so that a wait written after it still runs after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BeforeAWait {
    /// Nothing: no one can tell it ran later.
    Stays,
    /// It is evaluated under a name, ahead of the wait.
    Named,
    /// It keeps its place and its own operands are named. A place that is not a
    /// scalar must stay the storage it names; an aggregate built after the wait
    /// from values computed before it is the same aggregate.
    OperandsNamed,
}

impl BeforeAWait {
    /// What `operand` needs when `later` is written after it, by what the wait
    /// takes ahead of it.
    pub(super) fn of(
        operand: &HirExpr,
        address_taken: &AddressTaken,
        later: &BindingWrites,
    ) -> Self {
        if address_taken.moves_unseen(operand, later) || lives_in_the_resume_frame(&operand.kind) {
            return Self::Stays;
        }
        match is_place_or_aggregate(&operand.kind) && !operand.ty.is_value_primitive() {
            true => Self::OperandsNamed,
            false => Self::Named,
        }
    }
}

/// Whether the value is storage of one resume, which a name would carry past it.
fn lives_in_the_resume_frame(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_) | HirExprKind::Error
    )
}

/// Whether the node names storage, views its operand or gathers its operands.
fn is_place_or_aggregate(kind: &HirExprKind) -> bool {
    matches!(
        kind,
        HirExprKind::AddrOf(_)
            | HirExprKind::Cast(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Deref(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::StructInit(_)
            | HirExprKind::StringConcat { .. }
    )
}

/// The operands a store evaluates to find the place it writes.
pub(super) fn place_operands_mut(target: &mut HirLValue) -> Vec<&mut HirExpr> {
    match target {
        HirLValue::Field { receiver, .. } => vec![receiver],
        HirLValue::Index { receiver, idx, .. } => vec![receiver, idx],
        HirLValue::Deref(pointer) => vec![pointer],
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => Vec::new(),
    }
}

/// The operands of `e` that always run, in the order they run.
///
/// An operand evaluated only on some paths is left out: moving a wait out of it
/// would run the wait on every path, so [`super::waiting_choices`] opens the node
/// instead. Every [`HirExprKind`] is named, so a new kind that can hold a wait is placed here
/// before the workspace compiles.
pub(super) fn eager_operands_mut(e: &mut HirExpr) -> Vec<&mut HirExpr> {
    match &mut e.kind {
        // The address read or fetched, and the temporary whose address is lent.
        HirExprKind::Prefetch(inner) | HirExprKind::AddrOf(inner) | HirExprKind::Deref(inner) => {
            vec![inner]
        }

        // Eager operands — descend so a nested await is hoisted ahead
        // of the host expression.
        HirExprKind::ArithBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::CmpBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::BitBinary(b) => vec![&mut b.lhs, &mut b.rhs],
        HirExprKind::Unary(u) => vec![&mut u.operand],
        HirExprKind::Cast(c) => vec![&mut c.expr],
        HirExprKind::Call(c) => c.args.iter_mut().collect(),
        HirExprKind::StringConcat { parts } => parts.iter_mut().collect(),
        HirExprKind::Assign(a) => {
            let mut operands = place_operands_mut(&mut a.target);
            operands.push(&mut a.value);
            operands
        }
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => vec![&mut f.receiver],
        HirExprKind::Index(i) => vec![&mut i.receiver, &mut i.idx],
        HirExprKind::TupleAccess { base, .. } => vec![base],
        HirExprKind::TupleInit(els) | HirExprKind::ArrayInit(els) => els.iter_mut().collect(),
        HirExprKind::HeapArrayInit { elements, .. } => elements.iter_mut().collect(),
        HirExprKind::ArrayConcat { segments, .. } => segments
            .iter_mut()
            .map(|seg| match seg {
                HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
            })
            .collect(),
        HirExprKind::StructInit(s) => s.fields.iter_mut().map(|f| &mut f.value).collect(),

        // A wait's own operands run before it does.
        HirExprKind::Await(a) => vec![&mut a.future],
        HirExprKind::AwaitTimeout(at) => vec![&mut at.future, &mut at.deadline],

        // A choice evaluates what it chooses on, then one of its branches.
        HirExprKind::LogicBinary(b) => vec![&mut b.lhs],
        HirExprKind::NullCoalesce(n) => vec![&mut n.lhs],
        HirExprKind::Ternary(c) => vec![&mut c.cond],
        HirExprKind::Match(m) => vec![&mut m.scrutinee],
        HirExprKind::MatchType(_) => Vec::new(),

        // Leaves — no sub-expression to descend into.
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
        | HirExprKind::SelfExpr
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Error => Vec::new(),

        // Not await-hoisting sites: the synthesised memory / refcount nodes wrap
        // a place, not a user operand; the allocation forms and the value forms
        // are not hoisted; and the concurrency nodes belong to the suspension
        // machinery.
        HirExprKind::EnumCtor { .. }
        | HirExprKind::RangeBinary(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::CoroCreate(_)

        // The futures buffer is a fresh `ArrayConcat`/array-literal built from
        // plain `Future<T>`-returning calls — no await can occur inside it —
        // so, like `CoroCreate`, it is opaque to the hoist descent.
        | HirExprKind::JoinCreate(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_hir_core::ids::{LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirConditional, HirFieldExpr};
    use axle_hir::stmt::HirBlock;

    use axle_sema_facts::place::addr_taken;

    use super::super::super::test_hir::{assign, call_expr, expr, expr_stmt, int_expr, sp};
    use super::*;

    const HELD: LocalId = LocalId::new(1);
    const LENT: LocalId = LocalId::new(2);
    const HOLDER: TypeId = TypeId::new(4);

    fn local(id: LocalId, ty: HirType) -> HirExpr {
        expr(HirExprKind::Local(id), ty)
    }

    fn field(ty: HirType) -> HirExpr {
        let access = HirFieldExpr {
            receiver: Box::new(local(HELD, HirType::User(HOLDER))),
            index: FieldIndex::new(0),
            origin: HOLDER,
            load_attrs: Default::default(),
            bytes: Default::default(),
            receiver_storage: Default::default(),
        };
        expr(HirExprKind::Field(access), ty)
    }

    /// What `operand` needs in a body that lends the address of [`LENT`].
    fn before_a_wait(operand: &HirExpr) -> BeforeAWait {
        before_a_wait_that_writes(operand, &BindingWrites::default())
    }

    /// [`before_a_wait`], when the wait takes the stores `later` along.
    fn before_a_wait_that_writes(operand: &HirExpr, later: &BindingWrites) -> BeforeAWait {
        let lends = expr(
            HirExprKind::AddrOf(Box::new(local(LENT, HirType::I32))),
            HirType::Unit,
        );
        let body = HirBlock::new(vec![expr_stmt(lends)], sp());
        BeforeAWait::of(operand, &addr_taken::collect(&body), later)
    }

    #[test]
    fn test_before_a_wait_what_no_one_can_see_move_stays() {
        assert_eq!(before_a_wait(&int_expr(1)), BeforeAWait::Stays);
        assert_eq!(
            before_a_wait(&local(HELD, HirType::I32)),
            BeforeAWait::Stays
        );
    }

    #[test]
    fn test_before_a_wait_a_local_another_name_can_write_is_named() {
        assert_eq!(
            before_a_wait(&local(LENT, HirType::I32)),
            BeforeAWait::Named
        );
    }

    #[test]
    fn test_before_a_wait_a_local_the_wait_writes_is_named() {
        let later = BindingWrites {
            locals: HashSet::from([HELD]),
            ..Default::default()
        };
        let read = local(HELD, HirType::I32);
        assert_eq!(before_a_wait_that_writes(&read, &later), BeforeAWait::Named);
    }

    #[test]
    fn test_before_a_wait_a_call_is_named_whatever_it_returns() {
        for ty in [HirType::I32, HirType::String, HirType::Unit] {
            assert_eq!(
                before_a_wait(&call_expr(0, Vec::new(), ty)),
                BeforeAWait::Named
            );
        }
    }

    /// A name for a text field would be a second name of the text.
    #[test]
    fn test_before_a_wait_a_field_is_named_only_when_it_holds_a_scalar() {
        assert_eq!(before_a_wait(&field(HirType::I32)), BeforeAWait::Named);
        assert_eq!(
            before_a_wait(&field(HirType::String)),
            BeforeAWait::OperandsNamed
        );
    }

    #[test]
    fn test_before_a_wait_a_text_built_from_parts_names_its_parts() {
        let parts = vec![call_expr(0, Vec::new(), HirType::String)];
        let text = expr(HirExprKind::StringConcat { parts }, HirType::String);
        assert_eq!(before_a_wait(&text), BeforeAWait::OperandsNamed);
    }

    #[test]
    fn test_eager_operands_come_in_the_order_they_run() {
        let mut call = call_expr(0, vec![int_expr(1), int_expr(2)], HirType::Unit);
        assert_eq!(ints(eager_operands_mut(&mut call)), [1, 2]);

        let place = HirLValue::Deref(Box::new(int_expr(1)));
        let mut store = assign(place, int_expr(2));
        assert_eq!(ints(eager_operands_mut(&mut store)), [1, 2]);
    }

    #[test]
    fn test_eager_operands_of_a_ternary_leave_its_branches_out() {
        const CONDITION: i128 = 3;
        let choice = HirConditional {
            cond: Box::new(int_expr(CONDITION)),
            then_expr: Box::new(int_expr(1)),
            else_expr: Box::new(int_expr(2)),
        };
        let mut choice = expr(HirExprKind::Ternary(choice), HirType::I32);
        assert_eq!(ints(eager_operands_mut(&mut choice)), [CONDITION]);
    }

    fn ints(operands: Vec<&mut HirExpr>) -> Vec<i128> {
        operands
            .into_iter()
            .filter_map(|operand| match operand.kind {
                HirExprKind::IntLiteral(value) => Some(value),
                _ => None,
            })
            .collect()
    }

    /// One operand of the simulated programs, over the names [`HELD`] and
    /// [`OTHER`]; [`LENT`] is written behind the names' back by a call.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Operand {
        Literal,
        Reads(LocalId),
        /// Assigns the constant to the name.
        Writes(LocalId, i64),
        /// Assigns one name to another.
        Copies {
            from: LocalId,
            to: LocalId,
        },
        /// A call that bumps [`LENT`] through its address and answers it.
        CallBumpsLent,
    }

    const OTHER: LocalId = LocalId::new(3);

    const OPERANDS: [Operand; 10] = [
        Operand::Literal,
        Operand::Reads(HELD),
        Operand::Reads(OTHER),
        Operand::Reads(LENT),
        Operand::Writes(HELD, 50),
        Operand::Writes(OTHER, 60),
        Operand::Writes(LENT, 70),
        Operand::Copies {
            from: HELD,
            to: OTHER,
        },
        Operand::Copies {
            from: OTHER,
            to: HELD,
        },
        Operand::CallBumpsLent,
    ];

    /// The names' values while a program runs.
    type Names = HashMap<LocalId, i64>;

    impl Operand {
        fn node(self) -> HirExpr {
            let store = |to, value| assign(HirLValue::Local(to), value);
            match self {
                Operand::Literal => int_expr(1),
                Operand::Reads(name) => local(name, HirType::I32),
                Operand::Writes(to, value) => store(to, int_expr(i128::from(value))),
                Operand::Copies { from, to } => store(to, local(from, HirType::I32)),
                Operand::CallBumpsLent => call_expr(0, Vec::new(), HirType::I32),
            }
        }

        /// What evaluating the operand answers, its stores left in `names`.
        fn evaluate(self, names: &mut Names) -> i64 {
            match self {
                Operand::Literal => 1,
                Operand::Reads(name) => names[&name],
                Operand::Writes(to, value) => {
                    names.insert(to, value);
                    value
                }
                Operand::Copies { from, to } => {
                    let value = names[&from];
                    names.insert(to, value);
                    value
                }
                Operand::CallBumpsLent => {
                    let bumped = names[&LENT] + 1;
                    names.insert(LENT, bumped);
                    bumped
                }
            }
        }
    }

    fn at_first() -> Names {
        HashMap::from([(HELD, 10), (OTHER, 20), (LENT, 30)])
    }

    /// `operands` run left to right, as the source says.
    fn as_written(operands: &[Operand]) -> (Vec<i64>, Names) {
        let mut names = at_first();
        let values = operands.iter().map(|o| o.evaluate(&mut names)).collect();
        (values, names)
    }

    /// `operands` run as the hoist leaves them: the named ones ahead, in order,
    /// and the ones that stay once all of those have run.
    fn as_hoisted(operands: &[Operand]) -> (Vec<i64>, Names) {
        let nodes: Vec<HirExpr> = operands.iter().map(|o| o.node()).collect();
        let later = BindingWrites::after_each(nodes.iter(), BindingWrites::default());
        let stays =
            |at: usize| before_a_wait_that_writes(&nodes[at], &later[at]) == BeforeAWait::Stays;
        let mut names = at_first();
        let mut values = vec![0; operands.len()];
        let ahead = (0..operands.len()).filter(|&at| !stays(at));
        let behind = (0..operands.len()).filter(|&at| stays(at));
        for at in ahead.chain(behind) {
            values[at] = operands[at].evaluate(&mut names);
        }
        (values, names)
    }

    /// Whatever three operands come before a wait, the program sees the values
    /// and the stores the source order gives.
    #[test]
    fn test_before_a_wait_every_triple_of_operands_reads_what_the_source_reads() {
        for first in OPERANDS {
            for second in OPERANDS {
                for third in OPERANDS {
                    let operands = [first, second, third];
                    assert_eq!(as_hoisted(&operands), as_written(&operands), "{operands:?}");
                }
            }
        }
    }

    /// The simulation is not green because everything is named: a read nothing
    /// later writes keeps its place.
    #[test]
    fn test_before_a_wait_a_read_nothing_later_writes_keeps_its_place() {
        let kept = OPERANDS
            .iter()
            .filter(|o| before_a_wait(&o.node()) == BeforeAWait::Stays)
            .count();
        assert_eq!(kept, 3, "the literal and the two names no pointer reaches");
    }
}
