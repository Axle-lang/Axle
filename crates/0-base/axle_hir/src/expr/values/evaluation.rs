//! Whether an expression may be evaluated again, or in another position, without
//! anyone being able to tell: `HirExpr::is_binding_place`,
//! `HirExpr::is_readable_twice`,
//! `HirExpr::is_repeatable_operand`, `HirExpr::is_function_of_bindings` and
//! `HirArithBinary::can_trap`.
//!
//! Pure and read-only, and read the *shape* accessors in
//! [`crate::expr::predicates`] (`is_repeatable_operand` over
//! [`HirExpr::trivial_leaf_children`]) rather than keeping a second copy of the
//! shape match.
//!
//! Each predicate answers the safe way for the shape it does not know, and
//! "safe" points in opposite directions. `is_binding_place` and
//! `is_repeatable_operand` are whitelists: a shape outside one answers `false`,
//! which is the **conservative** verdict, so a new `HirExprKind` keeps the safe
//! lowering until it is classified. `can_trap` is a blacklist narrowed to the
//! operations that carry a check: a guarded `/` or `%`, and, under a policy that
//! traps on overflow, an exact integer `+ - *` no analysis proved to fit. A shape
//! outside them answers `false`, the
//! **permissive** verdict "does not abort". That is sound only because every other
//! arithmetic operation the language offers is total (a wrapping, saturating or
//! reporting one, `<<`), so a new operation must itself be total before `false`
//! is the right answer for it.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, CastKind, UnaryOp};
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow};

use crate::expr::{HirArithBinary, HirExpr, HirExprKind};

impl HirExpr {
    /// `true` for a name, or a field read down a chain of names.
    ///
    /// A field of a held object is storage its owner keeps, so reading it is as
    /// unobservable as reading the name itself. An index or a call anywhere in
    /// the chain can throw or act, and a cast may be a shared-handle view that
    /// hides an ownership step: all are refused.
    pub fn is_binding_place(&self) -> bool {
        if let HirExprKind::Field(field) = &self.kind {
            return field.receiver.is_binding_place();
        }
        matches!(
            self.kind,
            HirExprKind::Local(_)
                | HirExprKind::Param(_)
                | HirExprKind::Global(_)
                | HirExprKind::SelfExpr
        )
    }

    /// `true` for a place that reading again reaches without running anything: a name,
    /// a field down a chain of names, or a slot at an index that is arithmetic over
    /// names. A cast on the way names the same storage.
    ///
    /// For a store that reads what it displaces before it writes. A call may act, and a
    /// dereference may follow a pointer the store moves: both are refused.
    pub fn is_readable_twice(&self) -> bool {
        let place = self.peel_casts();
        if let HirExprKind::Field(read) | HirExprKind::SafeField(read) = &place.kind {
            return read.receiver.is_readable_twice();
        }
        if let HirExprKind::Index(slot) = &place.kind {
            return slot.receiver.is_readable_twice() && slot.idx.is_pure_arith_leaf();
        }
        matches!(
            place.kind,
            HirExprKind::SelfExpr | HirExprKind::Param(_) | HirExprKind::Local(_)
        )
    }

    /// `true` for a value built only of names, literals, arithmetic that cannot
    /// trap and plain integer width changes: evaluating it twice yields the same
    /// value and does no work a CSE would not fold.
    ///
    /// A checked narrowing traps, and a float or class cast is not index
    /// arithmetic; both are refused with every call and every memory read.
    pub fn is_repeatable_operand(&self) -> bool {
        self.is_repeatable_operand_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// `true` for a value nobody can tell was evaluated later than it is
    /// written: a constant, a name, the address of a name, the payload view of a
    /// named handle, and arithmetic over those that cannot trap.
    ///
    /// A call acts, an index can throw and a field can be written meanwhile: all
    /// are refused. The answer holds only while no pointer reaches the names it
    /// reads, which is a fact of the function and not of the expression.
    pub fn is_inert_operand(&self) -> bool {
        if let HirExprKind::AddrOf(place) = &self.kind {
            return place.is_binding_place();
        }
        if let HirExprKind::Cast(cast) = &self.kind {
            if cast.kind.is_shared_payload() {
                return cast.expr.is_binding_place();
            }
        }
        // Constants the trivial leaves leave out.
        let is_constant = matches!(
            self.kind,
            HirExprKind::StringLiteral(_) | HirExprKind::NullLiteral | HirExprKind::Global(_)
        );
        is_constant || self.is_repeatable_operand()
    }

    /// [`Self::is_repeatable_operand`] under an explicit `policy` rather than
    /// the language's.
    pub fn is_repeatable_operand_under(&self, policy: PlainOverflow) -> bool {
        if let HirExprKind::Cast(cast) = &self.kind {
            return matches!(cast.kind, CastKind::IntWidening | CastKind::IntTruncation)
                && cast.expr.is_repeatable_operand_under(policy);
        }
        if let HirExprKind::ArithBinary(arith) = &self.kind {
            if arith.can_trap_under(policy) {
                return false;
            }
        }
        if self.is_trapping_negation_under(policy) {
            return false;
        }
        self.trivial_leaf_children().is_some_and(|children| {
            children
                .into_iter()
                .all(|child| child.is_repeatable_operand_under(policy))
        })
    }

    /// `true` for an integer `-x` that can still abort under `policy`: it
    /// leaves the width at the minimum, and its own overflow verdict says
    /// whether that is checked or proven away. A float `-x` lowers to a total
    /// `fneg`.
    pub(crate) fn is_trapping_negation_under(&self, policy: PlainOverflow) -> bool {
        let HirExprKind::Unary(unary) = &self.kind else {
            return false;
        };
        matches!(unary.op, UnaryOp::Neg)
            && self.ty.is_integer()
            && unary.exactness.can_trap_under(policy)
    }
}

impl HirExpr {
    /// `true` for a value that changes only when a binding it names is written:
    /// names, literals, arithmetic, plain integer width changes, the length of an
    /// array held in a local or a parameter, and the byte length of a string.
    ///
    /// Unlike [`Self::is_repeatable_operand`] a division counts, since evaluating
    /// it again traps exactly where the first evaluation did. A call, an index, a
    /// field read and the length of an array held in a field are refused: the
    /// program can change what they answer without writing any name the
    /// expression mentions.
    pub fn is_function_of_bindings(&self) -> bool {
        if let HirExprKind::ArrayLen(len) = &self.kind {
            return matches!(
                len.receiver.kind,
                HirExprKind::Local(_) | HirExprKind::Param(_)
            );
        }
        if let HirExprKind::Cast(cast) = &self.kind {
            return matches!(cast.kind, CastKind::IntWidening | CastKind::IntTruncation)
                && cast.expr.is_function_of_bindings();
        }
        if let HirExprKind::Call(call) = &self.kind {
            return call.target.is_string_byte_length()
                && call.args.iter().all(HirExpr::is_function_of_bindings);
        }
        self.trivial_leaf_children()
            .is_some_and(|children| children.into_iter().all(HirExpr::is_function_of_bindings))
    }

    /// `true` for a value a splice may copy into several positions of the body
    /// it opens, or drop: a [`Self::is_pure_arith_leaf`] tree, or a
    /// [`Self::is_repeatable_operand`] one, which adds the plain integer width
    /// changes a literal needs to meet a wider parameter.
    pub fn is_duplicable_operand(&self) -> bool {
        self.is_pure_arith_leaf() || self.is_repeatable_operand()
    }

    /// `true` for a value that may travel with the statement it belongs to when
    /// that statement is moved, in order, into another body: names, a field read
    /// down a chain of names, literals, arithmetic, plain integer width changes
    /// and the byte length of a string.
    ///
    /// Wider than [`Self::is_duplicable_operand`] by the memory read, which is
    /// why it fits a value that **moves** and never one that is **copied**: a
    /// splice that keeps the callee's statements in their own order reads every
    /// field at the point the callee read it, while a copy would read it again
    /// after whatever ran in between. A call, an index, an allocation and a cast
    /// that is not a plain width change stay out.
    pub fn is_relocatable_operand(&self) -> bool {
        if self.is_binding_place() {
            return true;
        }
        match &self.kind {
            HirExprKind::Cast(cast) => {
                let plain_width_change =
                    matches!(cast.kind, CastKind::IntWidening | CastKind::IntTruncation);
                plain_width_change && cast.expr.is_relocatable_operand()
            }
            HirExprKind::Call(call) => {
                call.target.is_string_byte_length()
                    && call.args.iter().all(HirExpr::is_relocatable_operand)
            }
            // Every other kind answers through its leaf children, and a kind with
            // none is refused; named one by one so a new kind is placed here.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => self
                .trivial_leaf_children()
                .is_some_and(|children| children.into_iter().all(HirExpr::is_relocatable_operand)),
        }
    }

    /// [`Self::is_relocatable_operand`], reading no local but those of
    /// `readable`: a value that may move into another body where only those
    /// names are bound.
    pub fn is_relocatable_over(&self, readable: &[LocalId]) -> bool {
        self.is_relocatable_operand()
            && self
                .locals_mentioned()
                .iter()
                .all(|local| readable.contains(local))
    }
}

impl HirArithBinary {
    /// `true` for an operation that can still abort the program: a `/` or `%`
    /// whose zero-divisor or overflow guard is still emitted, or an integer
    /// `+ - *` whose overflow check is, under a policy that traps.
    ///
    /// Read off the stamped [`axle_hir_core::verdict::DivFacts`] and [`axle_hir_core::verdict::OverflowSafety`], so
    /// an operation a pass proved harmless is not refused. An unstamped one
    /// keeps its guards. A division answers through
    /// [`Self::division_cannot_trap`], the one door for "can this division abort".
    pub fn can_trap(&self) -> bool {
        self.can_trap_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::can_trap`] under an explicit `policy` rather than the language's.
    pub fn can_trap_under(&self, policy: PlainOverflow) -> bool {
        match self.op {
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => self.can_trap_on_overflow_under(policy),
            ArithOp::Div | ArithOp::Mod => !self.division_cannot_trap(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, StringId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        ArithFit, ArithOverflow, DivFacts, DivGuard, OverflowSafety, PlainOverflow,
    };

    use super::*;
    use crate::expr::{HirCallExpr, HirCallTarget, HirCastExpr, HirFieldExpr, HirIndexExpr};

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn local() -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(0)))
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            FieldIndex::new(1),
            TypeId::new(1),
        )))
    }

    fn cast(kind: CastKind, operand: HirExpr) -> HirExpr {
        expr(HirExprKind::Cast(HirCastExpr {
            expr: Box::new(operand),
            to: HirType::I32,
            kind,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }))
    }

    fn arith(op: ArithOp, guard: DivGuard, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let div = DivFacts {
            guard: Stamped::new(guard, PassId::DivGuard, Reason::ProvenPositiveDivisorRange),
            ..DivFacts::default()
        };
        expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Some(Box::new(div)),
            signedness: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I32,
            exactness: Default::default(),
        }))
    }

    #[test]
    fn test_is_binding_place_accepts_a_name_and_a_field_chain() {
        assert!(local().is_binding_place());
        assert!(field_of(field_of(local())).is_binding_place());
    }

    #[test]
    fn test_is_binding_place_refuses_a_cast_view_and_a_literal() {
        assert!(!cast(CastKind::SharedPayload, local()).is_binding_place());
        assert!(!field_of(cast(CastKind::SharedPayload, local())).is_binding_place());
        assert!(!expr(HirExprKind::IntLiteral(1)).is_binding_place());
    }

    fn slot_of(array: HirExpr, index: HirExpr) -> HirExpr {
        expr(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(array),
            idx: Box::new(index),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        }))
    }

    fn a_call() -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    #[test]
    fn test_is_readable_twice_accepts_names_fields_slots_and_the_casts_between() {
        assert!(local().is_readable_twice());
        assert!(expr(HirExprKind::SelfExpr).is_readable_twice());
        assert!(field_of(cast(CastKind::NullableUnwrap, local())).is_readable_twice());
        assert!(field_of(cast(CastKind::SharedPayload, field_of(local()))).is_readable_twice());
        assert!(field_of(slot_of(field_of(local()), local())).is_readable_twice());
    }

    /// Wherever the call sits, a second reading would run it again.
    #[test]
    fn test_is_readable_twice_refuses_a_call_at_every_depth() {
        assert!(!a_call().is_readable_twice());
        assert!(!field_of(cast(CastKind::NullableUnwrap, a_call())).is_readable_twice());
        assert!(!slot_of(local(), a_call()).is_readable_twice());
        assert!(!field_of(slot_of(a_call(), local())).is_readable_twice());
    }

    /// A pointer may be moved by the very store that reads through it.
    #[test]
    fn test_is_readable_twice_refuses_a_dereference() {
        let through = expr(HirExprKind::Deref(Box::new(local())));
        assert!(!field_of(through).is_readable_twice());
    }

    /// Gives an arithmetic node the overflow verdict a test is about, leaving
    /// every other node untouched.
    fn with_overflow(mut node: HirExpr, safety: OverflowSafety) -> HirExpr {
        if let HirExprKind::ArithBinary(b) = &mut node.kind {
            b.exactness = safety;
        }
        node
    }

    fn wrapping() -> OverflowSafety {
        OverflowSafety::of(ArithOverflow::Wrapping)
    }

    fn proven() -> OverflowSafety {
        let mut safety = OverflowSafety::default();
        safety.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        safety
    }

    #[test]
    fn test_is_repeatable_operand_accepts_wrapping_arithmetic_and_width_changes() {
        let sum = with_overflow(
            arith(ArithOp::Add, DivGuard::Checked, local(), local()),
            wrapping(),
        );
        assert!(cast(CastKind::IntTruncation, sum).is_repeatable_operand());
    }

    #[test]
    fn test_is_repeatable_operand_accepts_an_exact_sum_proven_to_fit() {
        let sum = with_overflow(
            arith(ArithOp::Add, DivGuard::Checked, local(), local()),
            proven(),
        );
        assert!(sum.is_repeatable_operand());
    }

    /// Whether a plain sum no analysis proved can abort follows the policy: it
    /// is repeatable only when the plain operator wraps. Both policies are asked
    /// directly, so neither answer depends on the language's current choice.
    #[test]
    fn test_is_repeatable_operand_of_an_unproven_plain_sum_follows_the_policy() {
        let sum = arith(ArithOp::Add, DivGuard::Checked, local(), local());
        assert!(!sum.is_repeatable_operand_under(PlainOverflow::Traps));
        assert!(sum.is_repeatable_operand_under(PlainOverflow::Wraps));
        assert_eq!(
            sum.is_repeatable_operand(),
            ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Wraps
        );
    }

    fn negation_with(safety: OverflowSafety) -> HirExpr {
        expr(HirExprKind::Unary(crate::expr::HirUnaryExpr {
            op: UnaryOp::Neg,
            operand: Box::new(local()),
            exactness: safety,
        }))
    }

    /// An integer negation follows its own overflow verdict like a binary
    /// `+ - *`: refused while it can abort, accepted once wrapping or proven.
    #[test]
    fn test_is_repeatable_operand_of_an_integer_negation_follows_its_verdict() {
        let unproven = negation_with(OverflowSafety::default());
        assert!(!unproven.is_repeatable_operand_under(PlainOverflow::Traps));
        assert!(unproven.is_repeatable_operand_under(PlainOverflow::Wraps));
        assert!(negation_with(proven()).is_repeatable_operand_under(PlainOverflow::Traps));
        assert!(negation_with(wrapping()).is_repeatable_operand_under(PlainOverflow::Traps));
    }

    #[test]
    fn test_is_repeatable_operand_refuses_a_trap() {
        let division = arith(ArithOp::Div, DivGuard::Checked, local(), local());
        assert!(!division.is_repeatable_operand());
        assert!(!cast(CastKind::CheckedIntNarrowing, local()).is_repeatable_operand());
    }

    #[test]
    fn test_is_repeatable_operand_accepts_a_division_proven_harmless() {
        let division = arith(
            ArithOp::Div,
            DivGuard::ProvenPositiveDivisor,
            local(),
            local(),
        );
        assert!(division.is_repeatable_operand());
    }

    #[test]
    fn test_can_trap_follows_the_stamped_guard() {
        let trap = |op, guard| {
            let HirExprKind::ArithBinary(b) = arith(op, guard, local(), local()).kind else {
                panic!("the fixture builds an arithmetic node");
            };
            b.can_trap()
        };
        assert!(trap(ArithOp::Mod, DivGuard::Checked));
        assert!(!trap(ArithOp::Mod, DivGuard::ProvenPositiveDivisor));
    }

    #[test]
    fn test_can_trap_literal_divisor_under_a_checked_guard_cannot_trap() {
        let trap = |divisor: HirExpr| {
            let HirExprKind::ArithBinary(b) =
                arith(ArithOp::Div, DivGuard::Checked, local(), divisor).kind
            else {
                panic!("the fixture builds an arithmetic node");
            };
            b.can_trap()
        };
        assert!(!trap(expr(HirExprKind::IntLiteral(2))));
        assert!(trap(expr(HirExprKind::IntLiteral(0))));
        assert!(trap(expr(HirExprKind::IntLiteral(-1))));
    }

    #[test]
    fn test_can_trap_follows_the_overflow_verdict() {
        let trap = |safety, policy| {
            let sum = with_overflow(
                arith(ArithOp::Mul, DivGuard::Checked, local(), local()),
                safety,
            );
            let HirExprKind::ArithBinary(b) = sum.kind else {
                panic!("the fixture builds an arithmetic node");
            };
            b.can_trap_under(policy)
        };
        assert!(trap(OverflowSafety::default(), PlainOverflow::Traps));
        assert!(!trap(OverflowSafety::default(), PlainOverflow::Wraps));
        for policy in [PlainOverflow::Traps, PlainOverflow::Wraps] {
            assert!(!trap(wrapping(), policy));
            assert!(!trap(proven(), policy));
        }
    }

    fn builtin_call(name: &str, operand: HirExpr) -> HirExpr {
        let id = axle_hir_core::tables::builtins::id_for(name).expect("the builtin is registered");
        expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Builtin(id),
            args: vec![operand],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    #[test]
    fn test_is_relocatable_operand_accepts_a_field_read_beside_arithmetic() {
        let sum = arith(
            ArithOp::Add,
            DivGuard::Checked,
            field_of(local()),
            cast(CastKind::IntWidening, local()),
        );
        assert!(sum.is_relocatable_operand());
        assert!(
            !sum.is_repeatable_operand(),
            "the memory read is what separates a moved value from a copied one"
        );
    }

    #[test]
    fn test_is_inert_operand_accepts_constants_names_and_their_addresses() {
        for inert in [
            expr(HirExprKind::IntLiteral(3)),
            expr(HirExprKind::BoolLiteral(true)),
            expr(HirExprKind::StringLiteral(StringId::new(0))),
            expr(HirExprKind::NullLiteral),
            expr(HirExprKind::SelfExpr),
            local(),
            expr(HirExprKind::AddrOf(Box::new(local()))),
            expr(HirExprKind::AddrOf(Box::new(field_of(local())))),
            cast(CastKind::SharedPayload, local()),
            cast(CastKind::IntWidening, local()),
        ] {
            assert!(inert.is_inert_operand(), "{inert:?}");
        }
    }

    #[test]
    fn test_is_inert_operand_refuses_what_acts_traps_or_reads_memory() {
        let call = || builtin_call(axle_common::abi::fn_name::STRING_CLONE, local());
        for acting in [
            call(),
            field_of(local()),
            expr(HirExprKind::AddrOf(Box::new(call()))),
            cast(CastKind::SharedPayload, call()),
            cast(CastKind::IntWidening, call()),
            cast(CastKind::CheckedIntNarrowing, local()),
            arith(ArithOp::Div, DivGuard::Checked, local(), local()),
        ] {
            assert!(!acting.is_inert_operand(), "{acting:?}");
        }
    }

    #[test]
    fn test_is_relocatable_operand_refuses_a_cast_view_and_a_checked_narrowing() {
        assert!(!field_of(cast(CastKind::SharedPayload, local())).is_relocatable_operand());
        assert!(!cast(CastKind::CheckedIntNarrowing, local()).is_relocatable_operand());
    }

    #[test]
    fn test_is_relocatable_operand_accepts_only_the_byte_length_call() {
        use axle_common::abi::fn_name;
        let length = builtin_call(fn_name::STRING_BYTE_LEN, local());
        assert!(length.is_relocatable_operand());
        let clone = builtin_call(fn_name::STRING_CLONE, local());
        assert!(!clone.is_relocatable_operand());
        let impure_operand = builtin_call(fn_name::STRING_BYTE_LEN, clone);
        assert!(!impure_operand.is_relocatable_operand());
    }

    #[test]
    fn test_is_function_of_bindings_accepts_arithmetic_a_division_and_an_array_length() {
        let division = arith(ArithOp::Div, DivGuard::Checked, local(), local());
        assert!(division.is_function_of_bindings());
        let length = expr(HirExprKind::ArrayLen(crate::expr::HirArrayLen {
            receiver: Box::new(local()),
            len_source: Default::default(),
        }));
        assert!(length.is_function_of_bindings());
        let sum = arith(ArithOp::Add, DivGuard::Checked, length, local());
        assert!(sum.is_function_of_bindings());
    }

    /// Reddens when a field chain's length counts as a function of bindings: the
    /// body can reassign the field, or a call can, without writing any name the
    /// length mentions, and the end would then be read again.
    #[test]
    fn test_is_function_of_bindings_refuses_the_length_of_an_array_held_in_a_field() {
        let length = expr(HirExprKind::ArrayLen(crate::expr::HirArrayLen {
            receiver: Box::new(field_of(local())),
            len_source: Default::default(),
        }));
        assert!(!length.is_function_of_bindings());
    }

    #[test]
    fn test_is_function_of_bindings_refuses_a_call_and_a_field_read() {
        let clone = builtin_call(axle_common::abi::fn_name::STRING_CLONE, local());
        assert!(!clone.is_function_of_bindings());
        assert!(!field_of(local()).is_function_of_bindings());
        let sum = arith(ArithOp::Add, DivGuard::Checked, local(), clone);
        assert!(!sum.is_function_of_bindings());
    }

    #[test]
    fn test_is_duplicable_operand_accepts_a_width_change_and_refuses_a_field() {
        assert!(cast(CastKind::IntWidening, local()).is_duplicable_operand());
        assert!(!field_of(local()).is_duplicable_operand());
    }
}
