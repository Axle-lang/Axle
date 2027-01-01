//! `HirExpr` classification predicates and leaf accessors — pure,
//! read-only helpers shared across sema passes and codegen so the
//! match arms that decide "is this a literal / pure leaf / trivial
//! sub-tree" live in one place.
//!
//! These answer *what shape* an expression has. The separate question — may it be
//! evaluated a second time, moved, or made to abort — is answered in
//! [`super::evaluation`], whose predicates read these accessors
//! (`is_repeatable_operand` over [`HirExpr::trivial_leaf_children`]) instead of
//! keeping a second copy of the shape match. The two modules are split by the
//! question asked, not by the syntax looked at.

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::ops::CastKind;
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow, ReadOnlyArgSource};

use crate::expr::writes::ExprWrite;
use crate::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue, LiteralRef, MutationRef};

impl HirExpr {
    /// `true` for what mints a fresh task row nothing else names: a `spawn`, a
    /// direct call to a machine, or a `Future::all`, whose row owns its children.
    pub fn is_launch(&self) -> bool {
        matches!(
            self.kind,
            HirExprKind::Spawn(_) | HirExprKind::CoroCreate(_) | HirExprKind::JoinCreate(_)
        )
    }

    /// The handle a wait asks about: `await h`, `h.timeout(ms)`, `h.isAlive()`.
    ///
    /// None of them gives the handle another name: the task it numbers is asked, and
    /// what comes out is the task's result or an answer about it.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn waited_handle(&self) -> Option<&HirExpr> {
        match &self.kind {
            HirExprKind::Await(wait) => Some(&wait.future),
            HirExprKind::AwaitTimeout(wait) => Some(&wait.future),
            HirExprKind::HandleIsDone(wait) => Some(&wait.handle),
            HirExprKind::HandleIsAlive(handle) => Some(handle),
            _ => None,
        }
    }

    /// `self` with every enclosing cast removed, whatever its kind.
    ///
    /// For a question about *which binding or field a value is read from*,
    /// where a conversion changes the width and not the source. A question
    /// about the value itself must not use it: a narrowing cast changes it
    /// (the value-preserving subset is [`Self::peel_widening_int_casts`]).
    pub fn peel_casts(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            expr = &cast.expr;
        }
        expr
    }

    /// `self` with the **value-preserving** integer casts removed: those whose
    /// source type fits in the target, so the value and its ordering are the
    /// same on both sides (`i < (n as i64)` relates exactly `i` and `n`).
    ///
    /// A narrowing cast can wrap to a different, even negative, value, and a
    /// same-width cast between a signed and an unsigned type changes everything
    /// above the signed maximum; both are left in place. A reader that then
    /// fails to recognise the operand drops a fact, which only keeps a check
    /// or a zeroing: the safe direction.
    pub fn peel_widening_int_casts(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            let preserves_the_value = match (expr.ty.int_kind(), cast.expr.ty.int_kind()) {
                (Some(outer), Some(inner)) => inner.fits_in(outer),
                (None, _) | (_, None) => false,
            };
            match preserves_the_value {
                true => expr = &cast.expr,
                false => break,
            }
        }
        expr
    }

    /// `true` when the value `self` computes, once the value-preserving casts
    /// are removed ([`Self::peel_widening_int_casts`]), is an unsigned integer
    /// of any width: below zero it wraps to the top of its type.
    pub fn is_unsigned_integer(&self) -> bool {
        self.peel_widening_int_casts()
            .ty
            .int_kind()
            .is_some_and(|kind| !kind.is_signed())
    }

    /// `true` when `self` is a bare read of `id`. A cast around the read is
    /// not looked through: a question about the value the program named
    /// wants the spelling it wrote, and [`Self::peel_casts`] is the door for
    /// the other question.
    pub fn is_local(&self, id: LocalId) -> bool {
        matches!(self.kind, HirExprKind::Local(read) if read == id)
    }

    /// `true` when `self` is `&local`, the address of a variable's own storage.
    pub fn is_address_of_local(&self) -> bool {
        matches!(
            &self.kind,
            HirExprKind::AddrOf(inner) if matches!(inner.kind, HirExprKind::Local(_))
        )
    }

    /// What `stamped` says about the storage a read-only parameter receives for
    /// `self` as the argument, kept only while it still describes `self`: the
    /// argument is, read whole, the parameter the stamp names, and
    /// `is_read_only_param` says the enclosing function takes it behind a
    /// read-only address. Anything else is a fresh copy, which is always a
    /// correct answer and costs a store.
    ///
    /// The one definition of "forwarded". A stamp is positional and travels with
    /// its call through rewrites that may replace an argument, so every reader
    /// (the tail-call walk, the freshness sweep, the argument-reach walk)
    /// asks it of the argument in hand instead of trusting the stamp.
    pub fn checked_read_only_source(
        &self,
        stamped: ReadOnlyArgSource,
        is_read_only_param: impl Fn(ParamId) -> bool,
    ) -> ReadOnlyArgSource {
        match stamped {
            ReadOnlyArgSource::FreshCopy => ReadOnlyArgSource::FreshCopy,
            ReadOnlyArgSource::CallersIncomingCopy(named) => {
                let reads_the_named_parameter = matches!(
                    self.kind,
                    HirExprKind::Param(read) if read == named
                );
                match reads_the_named_parameter && is_read_only_param(named) {
                    true => stamped,
                    false => ReadOnlyArgSource::FreshCopy,
                }
            }
        }
    }

    /// `self` with every enclosing `NullableWrap` cast removed — the implicit
    /// `T` to `T?` lift sema inserts around a value stored in a nullable slot.
    /// Any other cast stops the peel.
    pub fn peel_nullable_wrap(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            if cast.kind != CastKind::NullableWrap {
                break;
            }
            expr = &cast.expr;
        }
        expr
    }

    /// The element count of an array literal ([`Self::as_array_literal`]), or
    /// `None` for any other expression.
    pub fn array_literal_len(&self) -> Option<u64> {
        let elements = self.as_array_literal()?;
        u64::try_from(elements.len()).ok()
    }

    /// `self` with every enclosing cast that keeps the operand's object
    /// ([`CastKind::keeps_the_object`]) removed: an argument widened into a
    /// parent class or a nullable parameter is still the binding it reads.
    pub fn peel_object_casts(&self) -> &HirExpr {
        let mut expr = self;
        while let HirExprKind::Cast(cast) = &expr.kind {
            if !cast.kind.keeps_the_object() {
                break;
            }
            expr = &cast.expr;
        }
        expr
    }

    /// The `Shared<T>` handle whose object or array `self` is a view of, `None` when
    /// `self` is no such view. A cast around the view retypes what it lends.
    pub fn shared_view_handle(&self) -> Option<&HirExpr> {
        let HirExprKind::Cast(cast) = &self.kind else {
            return None;
        };
        match cast.kind.is_shared_payload() {
            true => Some(&cast.expr),
            false => cast.expr.shared_view_handle(),
        }
    }

    /// The **destination** `self` stores into, or `None` when it names no
    /// destination. Canonical accessor so write-tracking passes (ownership,
    /// slot-class, escape, …) don't each re-match the mutation variants to reach
    /// the target.
    ///
    /// Narrower than "does this expression write", and deliberately: handing out
    /// an address ([`crate::expr::ExprWrite::AddrOf`]) writes through an
    /// operand without naming a destination, so it answers `None` here. A caller
    /// tracking every write — rather than every store target — asks
    /// [`HirExprKind::write`] and handles both arms.
    ///
    /// # Why it is not its own match
    ///
    /// The classification is [`HirExprKind::write`]'s, whose match is
    /// exhaustive with no wildcard: an expression kind that starts carrying an
    /// [`HirLValue`] has to be classified there or the workspace stops
    /// compiling. Spelled here as a second `if let` chain it would have an
    /// invisible `else → None` that reads as "writes nothing" and is believed —
    /// silently wrong for exactly the one commit that adds the variant. Reading
    /// the verdict instead means this predicate inherits the exhaustiveness
    /// rather than promising to be kept in step with it.
    pub fn lvalue_write_target(&self) -> Option<&HirLValue> {
        match self.kind.write() {
            Some(ExprWrite::Place(lv)) => Some(lv),
            // Not a destination: `&x` names an operand and gives up on knowing
            // what is written through it, which is a different question.
            Some(ExprWrite::AddrOf(_)) | None => None,
        }
    }

    /// The local a plain `=` stores into, and the value it stores. A compound
    /// store reads the local first, so it is another question.
    pub fn stored_into_local(&self) -> Option<(LocalId, &HirExpr)> {
        let Some(MutationRef::Assign(assign)) = self.as_mutation() else {
            return None;
        };
        Some((assign.target.as_local()?, assign.value.as_ref()))
    }

    /// `true` for a bare `null`, or one widened to the type of its place.
    pub fn is_null_literal(&self) -> bool {
        self.peel_casts().as_literal() == Some(LiteralRef::Null)
    }

    /// The local this expression writes, when it writes a bare local.
    pub fn written_local(&self) -> Option<LocalId> {
        self.lvalue_write_target().and_then(HirLValue::as_local)
    }

    /// `true` iff `self` is a side-effect-free arithmetic / read tree over
    /// literals, scalar globals, locals, params and `self`. The accepted shape
    /// is recursive over `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary`
    /// operands; everything else (`Call`, allocations, `Index` / `Field`,
    /// branches, …) returns `false`.
    ///
    /// The sema passes that need a body free of memory and effects
    /// (`hir_analyses::purity`, the `array_idioms` fission) ask this one
    /// predicate, so a new [`HirExprKind`] is decided at one site.
    pub fn is_pure_arith_leaf(&self) -> bool {
        let Some(children) = self.trivial_leaf_children() else {
            return false;
        };
        children.iter().all(|c| c.is_pure_arith_leaf())
    }

    /// `true` iff dropping `self` unevaluated changes nothing the program can
    /// observe: a [`Self::is_pure_arith_leaf`] tree in which no `/` or `%` can
    /// still abort ([`crate::expr::HirArithBinary::can_trap`]).
    ///
    /// Purity alone is the wrong test for removal: a division is pure in value
    /// and still ends the program on a zero divisor, and a plain sum can abort
    /// on an overflow when the plain operator traps, so an unread `a / b` or
    /// `a + b` is the only place that trap is written. An integer negation
    /// follows its own overflow verdict the same way. Which way it errs: an
    /// operation whose guards a pass has not yet proven away reads as trapping
    /// and is kept.
    pub fn can_be_discarded(&self) -> bool {
        self.can_be_discarded_under(ArithOverflow::PLAIN_OPERATOR)
    }

    /// [`Self::can_be_discarded`] under an explicit `policy` rather than the
    /// language's.
    pub fn can_be_discarded_under(&self, policy: PlainOverflow) -> bool {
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
                .all(|child| child.can_be_discarded_under(policy))
        })
    }

    /// `true` when `self` reads a strong `Shared<T>` handle out of a field or
    /// an element (`o.table`, `arr[i]`) through a chain with no effect.
    ///
    /// Such a read is the one alias whose copy owes a `RefcountInc` the
    /// balancer can always write, since the chain can be evaluated twice: a
    /// chain holding a call answers `false`. So whatever keeps the value pays
    /// a count of its own, and the container it was read out of keeps only
    /// its own.
    pub fn is_counted_projection(&self) -> bool {
        let is_projection = matches!(
            self.kind,
            HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_)
        );
        is_projection && self.ty.is_strong_refcounted() && self.is_read_only_expr()
    }

    /// `true` iff evaluating `self` only **reads** memory (or touches
    /// none at all) and performs no write, call, allocation, throw, or
    /// other observable effect. A superset of [`Self::is_pure_arith_leaf`]
    /// that additionally accepts field / index / deref / tuple reads.
    ///
    /// Drives `MemoryEffect::ReadOnly`: a function whose body is built
    /// exclusively from read-only expressions earns LLVM `memory(read)`.
    ///
    /// Conservative by construction — every variant outside the explicit
    /// read-only whitelist answers `false`, so claiming read-only is a
    /// sound over-approximation: the worst case is a missed optimisation
    /// (the function stays `Unknown`), never a wrong attribute. A new
    /// [`HirExprKind`] joining the enum trips the `wildcard_enum_match_arm`
    /// deny-lint and defaults to "not provably read-only" until a
    /// maintainer classifies it.
    pub fn is_read_only_expr(&self) -> bool {
        self.is_read_only_but_for_quiet_calls(&|_| false)
    }

    /// [`Self::is_read_only_expr`] over an expression that may also hold calls:
    /// a call is admitted when it names its callee directly
    /// ([`HirCallTarget::Function`]), `is_quiet` accepts that callee, and every
    /// argument is itself admitted.
    ///
    /// For a caller whose question is not "does this write" but "can evaluating
    /// this leave the enclosing iteration": a quiet callee returns normally, so
    /// the shape rules of the read-only whitelist are all that remain. Any other
    /// call shape — a method (an override may run), a trait dispatch, a builtin,
    /// an indirect or imported callee — has no single body to ask, and refuses.
    ///
    /// The whitelist walk itself: [`Self::is_read_only_expr`] is this with no
    /// callee vouched for.
    pub fn is_read_only_but_for_quiet_calls(&self, is_quiet: &dyn Fn(FunctionId) -> bool) -> bool {
        let read_only = |expr: &HirExpr| expr.is_read_only_but_for_quiet_calls(is_quiet);
        match &self.kind {
            // Architecturally a hint: it moves a line between cache levels and
            // stores nothing, so a body holding one is still read-only.
            HirExprKind::Prefetch(inner) => read_only(inner),

            // Leaves with no memory access at all.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)

            // A closure env read is a pure load — no write / call / alloc.
            | HirExprKind::EnvCapture(_)
            | HirExprKind::SelfExpr => true,

            // Memory reads — read-only iff the read sub-expressions are.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => read_only(&f.receiver),
            HirExprKind::Index(i) => read_only(&i.receiver) && read_only(&i.idx),
            HirExprKind::Deref(inner) => read_only(inner),
            HirExprKind::ArrayLen(l) => read_only(&l.receiver),
            HirExprKind::TupleAccess { base, .. } => read_only(base),

            // Pure combinators over read-only operands.
            HirExprKind::Unary(u) => read_only(&u.operand),
            HirExprKind::ArithBinary(b) => read_only(&b.lhs) && read_only(&b.rhs),
            HirExprKind::CmpBinary(b) => read_only(&b.lhs) && read_only(&b.rhs),
            HirExprKind::BitBinary(b) => read_only(&b.lhs) && read_only(&b.rhs),
            HirExprKind::LogicBinary(b) => read_only(&b.lhs) && read_only(&b.rhs),

            // A cast is a value conversion — except the one that can abort:
            // reading through a trapping cast would let a caller claim
            // `memory(read)` + `willreturn` over a call that writes and exits,
            // which LLVM may then delete when its result is unused.
            HirExprKind::Cast(c) => !c.kind.is_trapping() && read_only(&c.expr),

            // A direct call is read-only only to the extent the caller vouches
            // for its callee; every other target names no single body.
            HirExprKind::Call(c) => match &c.target {
                HirCallTarget::Function(callee) => {
                    is_quiet(*callee) && c.args.iter().all(read_only)
                }
                HirCallTarget::Method { .. }
                | HirCallTarget::TraitMethod { .. }
                | HirCallTarget::Builtin(_)
                | HirCallTarget::Constructor(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_) => false,
            },

            // Everything else may write / call / allocate / throw, or
            // carries control flow this flat predicate does not track —
            // listed explicitly so the deny-lint forces a decision when
            // a new variant lands.
            HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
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
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, StringId, TypeId};
    use axle_hir_core::ops::{ArithOp, CastKind, UnaryOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        ArithFit, ArithOverflow, DivFacts, DivGuard, LentArguments, OverflowSafety, PlainOverflow,
    };

    use super::*;
    use crate::expr::{
        CallEffect, HirArithBinary, HirCallExpr, HirCallTarget, HirCoroCreate, HirFieldExpr,
        HirUnaryExpr,
    };
    use crate::expr::{HirAssignExpr, HirCastExpr};

    const LITERAL: i128 = 42;
    const FIRST_FIELD: FieldIndex = FieldIndex::new(0);
    const OWNER_TYPE: TypeId = TypeId::new(1);

    fn cast_of(kind: CastKind, inner: HirExpr) -> HirExpr {
        let to = HirType::I32;
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                signedness: ScalarSignedness::default(),
                expr: Box::new(inner),
                to,
                kind,
                narrowing_fit: Default::default(),
            }),
        )
    }

    #[test]
    fn test_shared_view_handle_is_found_under_either_view_and_a_cast_around_it() {
        let is_a_local = |handle: &HirExpr| handle.reads_local().is_some();
        for view in [CastKind::SharedPayload, CastKind::SharedArrayPayload] {
            let lent = cast_of(view, local_read());
            assert!(lent.shared_view_handle().is_some_and(is_a_local));
            let widened = cast_of(CastKind::Upcast, lent);
            assert!(widened.shared_view_handle().is_some_and(is_a_local));
        }
    }

    #[test]
    fn test_shared_view_handle_of_a_handle_or_a_plain_cast_is_none() {
        assert!(local_read().shared_view_handle().is_none());
        let cast = cast_of(CastKind::Upcast, local_read());
        assert!(cast.shared_view_handle().is_none());
    }

    fn local_read() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn int_literal(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    fn cast_over(kind: CastKind, operand: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(operand),
                to: HirType::I64,
                kind,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn arith_with(op: ArithOp, div: Option<Box<DivFacts>>, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: Default::default(),
                div,
                exactness: Default::default(),
            }),
        )
    }

    /// The division plan a pass stamps when it has proven the given guard away
    /// (or kept it), with the provenance the range analysis would record.
    fn division_under(guard: DivGuard) -> Option<Box<DivFacts>> {
        Some(Box::new(DivFacts {
            guard: Stamped::new(guard, PassId::DivGuard, Reason::ProvenPositiveDivisorRange),
            ..DivFacts::default()
        }))
    }

    fn call_to_function() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    #[test]
    fn test_is_address_of_local_only_for_a_local_operand() {
        let address_of = |operand: HirExpr| {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::AddrOf(Box::new(operand)),
            )
        };

        assert!(address_of(local_read()).is_address_of_local());
        assert!(!address_of(int_literal(LITERAL)).is_address_of_local());
        assert!(!local_read().is_address_of_local());
    }

    #[test]
    fn test_is_launch_coroutine_creation_is_a_launch() {
        let launch = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::CoroCreate(HirCoroCreate {
                resume: FunctionId::new(0),
                frame_type: OWNER_TYPE,
                args: Vec::new(),
                lent_arguments: LentArguments::default(),
            }),
        );
        assert!(launch.is_launch());
    }

    #[test]
    fn test_is_local_bare_read_of_the_named_local_answers_true() {
        assert!(local_read().is_local(LocalId::new(0)));
    }

    #[test]
    fn test_is_local_other_local_or_a_literal_answers_false() {
        assert!(!local_read().is_local(LocalId::new(1)));
        assert!(!int_literal(LITERAL).is_local(LocalId::new(0)));
    }

    /// The cast is not peeled: a caller that wants through-casts uses `peel_casts`.
    #[test]
    fn test_is_local_does_not_look_through_a_cast() {
        let cast = cast_over(CastKind::IntWidening, local_read());
        assert!(!cast.is_local(LocalId::new(0)));
        assert!(cast.peel_casts().is_local(LocalId::new(0)));
    }

    #[test]
    fn test_peel_casts_strips_every_cast_layer_down_to_the_operand() {
        let nested = cast_over(
            CastKind::IntWidening,
            cast_over(CastKind::NullableWrap, local_read()),
        );
        assert!(matches!(nested.peel_casts().kind, HirExprKind::Local(_)));
    }

    #[test]
    fn test_peel_nullable_wrap_strips_only_nullable_wraps() {
        let wrapped = cast_over(
            CastKind::NullableWrap,
            cast_over(CastKind::NullableWrap, local_read()),
        );
        assert!(matches!(
            wrapped.peel_nullable_wrap().kind,
            HirExprKind::Local(_)
        ));
    }

    /// A value conversion between the wrap and its operand stops the peel: the
    /// conversion changes what the nullable slot holds, so the wrap is not the
    /// last word on the value.
    #[test]
    fn test_peel_nullable_wrap_stops_at_a_conversion() {
        let stopped = cast_over(
            CastKind::NullableWrap,
            cast_over(CastKind::IntWidening, local_read()),
        );
        assert!(matches!(
            stopped.peel_nullable_wrap().kind,
            HirExprKind::Cast(ref cast) if cast.kind == CastKind::IntWidening
        ));
    }

    #[test]
    fn test_lvalue_write_target_address_of_names_no_destination() {
        let address = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::AddrOf(Box::new(local_read())),
        );
        assert!(address.lvalue_write_target().is_none());
    }

    #[test]
    fn test_is_pure_arith_leaf_arithmetic_over_locals_is_pure() {
        let e = arith_with(ArithOp::Add, None, local_read(), int_literal(LITERAL));
        assert!(e.is_pure_arith_leaf());
    }

    #[test]
    fn test_is_pure_arith_leaf_call_operand_makes_the_tree_impure() {
        let e = arith_with(ArithOp::Add, None, local_read(), call_to_function());
        assert!(!e.is_pure_arith_leaf());
    }

    #[test]
    fn test_is_pure_arith_leaf_string_literal_is_refused() {
        let literal = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(StringId::new(0)),
        );
        assert!(!literal.is_pure_arith_leaf());
    }

    /// `arith_with`, under the overflow verdict the test is about.
    fn arith_under(safety: OverflowSafety, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let mut e = arith_with(ArithOp::Add, None, lhs, rhs);
        if let HirExprKind::ArithBinary(b) = &mut e.kind {
            b.exactness = safety;
        }
        e
    }

    #[test]
    fn test_can_be_discarded_wrapping_arithmetic_is_discardable() {
        let e = arith_under(
            OverflowSafety::of(ArithOverflow::Wrapping),
            local_read(),
            int_literal(LITERAL),
        );
        assert!(e.can_be_discarded());
    }

    #[test]
    fn test_can_be_discarded_exact_sum_proven_to_fit_is_discardable() {
        let mut safety = OverflowSafety::default();
        safety.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        let e = arith_under(safety, local_read(), int_literal(LITERAL));
        assert!(e.can_be_discarded());
    }

    /// Dropping an unproven plain sum drops the trap it raises on overflow, when
    /// the plain operator traps; a wrapping one has nothing to lose. Both
    /// policies are asked directly, so neither answer depends on the language's
    /// current choice.
    #[test]
    fn test_can_be_discarded_unproven_plain_sum_follows_the_policy() {
        let e = arith_under(
            OverflowSafety::default(),
            local_read(),
            int_literal(LITERAL),
        );
        assert!(!e.can_be_discarded_under(PlainOverflow::Traps));
        assert!(e.can_be_discarded_under(PlainOverflow::Wraps));
        assert_eq!(
            e.can_be_discarded(),
            ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Wraps
        );
    }

    fn negation_under(safety: OverflowSafety) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(local_read()),
                exactness: safety,
            }),
        )
    }

    /// An integer negation is dropped only once its own verdict says it cannot
    /// abort: wrapping, proven to fit, or a policy that wraps.
    #[test]
    fn test_can_be_discarded_integer_negation_follows_its_verdict() {
        let unproven = negation_under(OverflowSafety::default());
        assert!(!unproven.can_be_discarded_under(PlainOverflow::Traps));
        assert!(unproven.can_be_discarded_under(PlainOverflow::Wraps));
        let wrapping = negation_under(OverflowSafety::of(ArithOverflow::Wrapping));
        assert!(wrapping.can_be_discarded_under(PlainOverflow::Traps));
    }

    /// An unstamped division keeps both guards, and dropping the read would drop
    /// the fault the zero-divisor guard raises.
    #[test]
    fn test_can_be_discarded_unstamped_division_is_kept() {
        let e = arith_with(ArithOp::Div, None, local_read(), local_read());
        assert!(!e.can_be_discarded());
    }

    #[test]
    fn test_can_be_discarded_division_proven_positive_is_discardable() {
        let e = arith_with(
            ArithOp::Div,
            division_under(DivGuard::ProvenPositiveDivisor),
            local_read(),
            local_read(),
        );
        assert!(e.can_be_discarded());
    }

    #[test]
    fn test_can_be_discarded_call_is_kept() {
        assert!(!call_to_function().can_be_discarded());
    }

    #[test]
    fn test_can_be_discarded_trapping_remainder_under_an_add_is_kept() {
        let remainder = arith_with(ArithOp::Mod, None, local_read(), local_read());
        let e = arith_with(ArithOp::Add, None, local_read(), remainder);
        assert!(!e.can_be_discarded());
    }

    fn field_of_type(ty: HirType, receiver: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver),
                FIRST_FIELD,
                OWNER_TYPE,
            )),
        )
    }

    fn shared_handle() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(OWNER_TYPE)))
    }

    #[test]
    fn test_is_counted_projection_shared_field_read_is_counted() {
        let read = field_of_type(shared_handle(), local_read());
        assert!(read.is_counted_projection());
    }

    /// A weak handle, an owned pointer and a scalar are not strong handles.
    #[test]
    fn test_is_counted_projection_other_field_types_are_not_counted() {
        let weak = HirType::HeapWeak(Box::new(HirType::User(OWNER_TYPE)));
        let owned = HirType::HeapOwned(Box::new(HirType::User(OWNER_TYPE)));
        for ty in [weak, owned, HirType::I32] {
            assert!(!field_of_type(ty, local_read()).is_counted_projection());
        }
    }

    /// A bare local of a shared type is an alias, not a projection.
    #[test]
    fn test_is_counted_projection_bare_local_is_not_a_projection() {
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            shared_handle(),
            HirExprKind::Local(LocalId::new(0)),
        );
        assert!(!local.is_counted_projection());
    }

    /// A chain holding a call cannot be evaluated twice, so no count can be
    /// taken for its copy.
    #[test]
    fn test_is_counted_projection_chain_through_a_call_is_not_counted() {
        let read = field_of_type(shared_handle(), call_to_function());
        assert!(!read.is_counted_projection());
    }

    #[test]
    fn test_is_read_only_expr_field_read_is_read_only() {
        let field = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(local_read()),
                FIRST_FIELD,
                OWNER_TYPE,
            )),
        );
        assert!(field.is_read_only_expr());
    }

    #[test]
    fn test_is_read_only_expr_store_is_not_read_only() {
        assert!(!assign_to_local(0).is_read_only_expr());
    }

    fn call_with(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(4),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    #[test]
    fn test_is_read_only_but_for_quiet_calls_quiet_direct_call_is_admitted() {
        let call = call_with(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![local_read()],
        );
        assert!(call.is_read_only_but_for_quiet_calls(&|callee| callee == FunctionId::new(0)));
        assert!(!call.is_read_only_expr());
    }

    #[test]
    fn test_is_read_only_but_for_quiet_calls_unvouched_callee_is_refused() {
        let call = call_with(HirCallTarget::Function(FunctionId::new(0)), Vec::new());
        assert!(!call.is_read_only_but_for_quiet_calls(&|_| false));
    }

    #[test]
    fn test_is_read_only_but_for_quiet_calls_a_write_in_an_argument_is_refused() {
        let call = call_with(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![assign_to_local(0)],
        );
        assert!(!call.is_read_only_but_for_quiet_calls(&|_| true));
    }

    #[test]
    fn test_is_read_only_but_for_quiet_calls_indirect_call_is_refused_whatever_is_vouched() {
        let call = call_with(HirCallTarget::Indirect(Box::new(local_read())), Vec::new());
        assert!(!call.is_read_only_but_for_quiet_calls(&|_| true));
    }

    /// A prefetch stores nothing, so it does not spoil the read-only claim of a
    /// body it sits in.
    #[test]
    fn test_is_read_only_expr_prefetch_of_a_read_stays_read_only() {
        let prefetch = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Prefetch(Box::new(local_read())),
        );
        assert!(prefetch.is_read_only_expr());
    }

    #[test]
    fn test_trivial_leaf_children_unary_exposes_its_operand() {
        let negated = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(local_read()),
                exactness: Default::default(),
            }),
        );
        assert_eq!(negated.trivial_leaf_children().map(|c| c.len()), Some(1));
    }

    #[test]
    fn test_trivial_leaf_children_binary_exposes_both_operands_in_order() {
        let e = arith_with(ArithOp::Add, None, local_read(), int_literal(LITERAL));
        let children = e
            .trivial_leaf_children()
            .expect("an arithmetic node is a trivial leaf shape");
        assert_eq!(children.len(), 2);
        assert!(matches!(children[0].kind, HirExprKind::Local(_)));
        assert!(matches!(children[1].kind, HirExprKind::IntLiteral(LITERAL)));
    }

    #[test]
    fn test_trivial_leaf_children_prefetch_is_refused_in_both_forms() {
        let mut prefetch = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Prefetch(Box::new(local_read())),
        );
        assert!(prefetch.trivial_leaf_children().is_none());
        assert!(prefetch.trivial_leaf_children_mut().is_none());
    }

    #[test]
    fn test_trivial_leaf_children_call_is_refused() {
        assert!(call_to_function().trivial_leaf_children().is_none());
    }

    fn assign_to_local(id: u32) -> HirExpr {
        let value = Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        ));
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value,
            }),
        )
    }

    #[test]
    fn test_lvalue_write_target_assign_returns_target() {
        let e = assign_to_local(2);
        assert_eq!(e.written_local(), Some(LocalId::new(2)));
    }

    #[test]
    fn test_lvalue_write_target_non_write_returns_none() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        assert!(e.lvalue_write_target().is_none());
    }

    fn cast_of_param(kind: CastKind) -> HirExpr {
        let operand = Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        ));
        HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I8,
            HirExprKind::Cast(HirCastExpr {
                expr: operand,
                to: HirType::I8,
                kind,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// A trapping cast calls out and exits: neither the read-only nor the
    /// argmem claim may cover it, or LLVM deletes the trap whose result is
    /// unused. The plain truncation of the same operand keeps both.
    #[test]
    fn test_read_only_predicates_refuse_a_trapping_cast() {
        let trapping = cast_of_param(CastKind::CheckedIntNarrowing);
        assert!(!trapping.is_read_only_expr());
        assert!(!trapping.is_arg_mem_read_expr());
        let plain = cast_of_param(CastKind::IntTruncation);
        assert!(plain.is_read_only_expr());
        assert!(plain.is_arg_mem_read_expr());
    }

    #[test]
    fn test_as_local_local_returns_id() {
        assert_eq!(
            HirLValue::Local(LocalId::new(5)).as_local(),
            Some(LocalId::new(5))
        );
    }

    #[test]
    fn test_as_local_param_returns_none() {
        assert!(HirLValue::Param(ParamId::new(0)).as_local().is_none());
    }

    fn global_of(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Global(axle_hir_core::ids::GlobalId::new(0)),
        )
    }

    #[test]
    fn test_trivial_leaf_children_scalar_global_is_a_leaf() {
        let mut global = global_of(HirType::I32);
        assert!(global.trivial_leaf_children().is_some_and(|c| c.is_empty()));
        assert!(global.trivial_leaf_children_mut().is_some());
    }

    /// A string global is refused exactly as a `StringLiteral` is.
    #[test]
    fn test_trivial_leaf_children_string_global_is_refused() {
        let mut global = global_of(HirType::String);
        assert!(global.trivial_leaf_children().is_none());
        assert!(global.trivial_leaf_children_mut().is_none());
    }

    const NAMED_PARAM: ParamId = ParamId::new(0);
    const OTHER_PARAM: ParamId = ParamId::new(1);

    fn param_read(param: ParamId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(OWNER_TYPE),
            HirExprKind::Param(param),
        )
    }

    #[test]
    fn test_checked_read_only_source_read_of_the_named_read_only_parameter_is_kept() {
        let stamped = ReadOnlyArgSource::CallersIncomingCopy(NAMED_PARAM);
        let kept = param_read(NAMED_PARAM).checked_read_only_source(stamped, |_| true);
        assert_eq!(kept, stamped);
    }

    /// The stamp names a parameter other than the one the argument reads: a
    /// rewrite replaced the argument and left the positional stamp behind.
    #[test]
    fn test_checked_read_only_source_stamp_for_another_parameter_is_a_fresh_copy() {
        let stamped = ReadOnlyArgSource::CallersIncomingCopy(OTHER_PARAM);
        let checked = param_read(NAMED_PARAM).checked_read_only_source(stamped, |_| true);
        assert_eq!(checked, ReadOnlyArgSource::FreshCopy);
    }

    #[test]
    fn test_checked_read_only_source_argument_that_is_not_a_parameter_is_a_fresh_copy() {
        let stamped = ReadOnlyArgSource::CallersIncomingCopy(NAMED_PARAM);
        let checked = local_read().checked_read_only_source(stamped, |_| true);
        assert_eq!(checked, ReadOnlyArgSource::FreshCopy);
    }

    #[test]
    fn test_checked_read_only_source_parameter_not_taken_by_read_only_address_is_a_fresh_copy() {
        let stamped = ReadOnlyArgSource::CallersIncomingCopy(NAMED_PARAM);
        let checked = param_read(NAMED_PARAM).checked_read_only_source(stamped, |_| false);
        assert_eq!(checked, ReadOnlyArgSource::FreshCopy);
    }

    #[test]
    fn test_checked_read_only_source_unstamped_argument_stays_a_fresh_copy() {
        let checked = param_read(NAMED_PARAM)
            .checked_read_only_source(ReadOnlyArgSource::FreshCopy, |_| true);
        assert_eq!(checked, ReadOnlyArgSource::FreshCopy);
    }

    #[test]
    fn test_stored_into_local_answers_a_plain_store_of_a_local_only() {
        let of = |kind| HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind);
        let store = |target| {
            of(HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(local_read()),
            }))
        };
        let target = LocalId::new(3);

        let stored = store(HirLValue::Local(target));
        assert_eq!(stored.stored_into_local().map(|(id, _)| id), Some(target));
        assert!(store(HirLValue::Param(ParamId::new(3)))
            .stored_into_local()
            .is_none());
        assert!(local_read().stored_into_local().is_none());
    }

    /// A `null` stays one under a widening; a value read as nullable is none.
    #[test]
    fn test_is_null_literal_reads_through_casts_and_refuses_a_value() {
        let null = || {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32.or_null(),
                HirExprKind::NullLiteral,
            )
        };
        assert!(null().is_null_literal());
        assert!(cast_over(CastKind::NullableWrap, null()).is_null_literal());
        assert!(!cast_over(CastKind::NullableWrap, int_literal(0)).is_null_literal());
        assert!(!local_read().is_null_literal());
    }
}

#[cfg(test)]
#[path = "predicates_tests.rs"]
mod predicates_tests;
