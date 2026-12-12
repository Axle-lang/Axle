//! Which expressions write, and what they write to — the single enumeration
//! every "does this body change that binding?" analysis rides.
//!
//! # Pipeline role
//!
//! An analysis that treats a binding as fixed over a region must first rule out
//! every write to it. Two of them do (`hir_passes::const_fold` propagating an
//! immutable `let`, `hir_analyses::len_source` folding a buffer's compile-time
//! count into an access's length source), and the relational engine's kill sets
//! ask the same question a third time. All three fail the same way: a write they
//! did not see becomes a value substituted, or a length assumed, that the running
//! program does not hold — a wrong constant, then a wrong bounds proof, then an
//! out-of-bounds access.
//!
//! Stating the answer here once makes the enumeration a *compiler-checked*
//! property rather than a claim each caller repeats. [`HirExprKind::write`]
//! matches exhaustively with no wildcard arm, so adding an expression kind that
//! carries an [`HirLValue`] breaks this build until it is classified. The
//! alternative — a `_ => None` in each caller — reads identically and is silently
//! wrong for exactly one commit, the one that adds the variant.
//!
//! # Entry / exit invariants
//!
//! Entry: any [`HirExpr`]. Exit: [`None`] iff the expression itself performs no
//! write; a caller still descends into subexpressions (through
//! [`crate::visitor::HirVisit`]) to reach nested ones.
//!
//! The classification is about the expression **node**, not its subtree: a call
//! whose argument contains an assignment answers [`None`] here, because the
//! assignment is its own node and the walk reaches it.

use crate::expr::{HirExpr, HirExprKind, HirLValue, PlaceStep, RootBinding};

/// What an expression writes.
///
/// Two shapes because the language has two, and they need different treatment:
/// a store names its destination as a place, while handing out an address names
/// an operand and gives up on knowing what happens next.
#[derive(Debug, Clone, Copy)]
pub enum ExprWrite<'a> {
    /// A store to a place — `x = v`, `x op= v`, `x++`. The [`HirLValue`] is the
    /// destination; whether it rebinds a name or writes *through* one is the
    /// caller's distinction to make (see [`HirLValue`]'s variants).
    Place(&'a HirLValue),
    /// The address of an operand is handed out (`&x`). Nothing here bounds what
    /// is written through it, so a caller that tracks writes must treat the
    /// operand's root binding as written from this point on.
    AddrOf(&'a HirExpr),
}

/// How far a write is followed from its destination to the binding it reaches.
///
/// The three readers of "which bindings does this body write" ask three real
/// questions, so the reach is the parameter — not three private matches over
/// the same classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteReach {
    /// Only a write that changes the binding's own value (`x = v`, `x op= v`,
    /// `x++`) or hands out the address of the bare name (`&x`). A store *through*
    /// the binding leaves its value intact and does not count.
    Rebinding,
    /// The binding whose slot **bytes** the write touches: a `Rebinding` write,
    /// plus a field or element store when the receiver is stored inline in the
    /// slot. A store through a pointer-like receiver reaches the pointee, not
    /// the slot; `&x.f` / `&x[i]` count for an inline receiver, since the
    /// pointer may store anywhere in the slot, and answer like the store for a
    /// pointer-like one.
    SlotBytes,
    /// The root binding behind any projection chain, indirections included
    /// (`a.b[i] = v`, `*p = v`, `&a.b`): every binding the write may change or
    /// give a pointer into.
    Rooted,
}

impl ExprWrite<'_> {
    /// The binding this write reaches at `reach`, or [`None`] when the write
    /// reaches no binding at that depth.
    ///
    /// # Which way it errs
    /// A deeper reach reports a superset of a shallower one, so the choice of
    /// reach is a choice of how much a caller declines: `Rooted` over-reports,
    /// `Rebinding` is the tightest claim and is right only for a caller that
    /// separately closes the through-pointer hole.
    pub fn binding(&self, reach: WriteReach) -> Option<RootBinding> {
        match self {
            ExprWrite::Place(target) => target.binding_at(reach),
            ExprWrite::AddrOf(operand) => match reach {
                WriteReach::Rebinding => RootBinding::named_by(operand),
                WriteReach::SlotBytes => operand.slot_bytes_binding_of_address(),
                WriteReach::Rooted => operand.root_binding(),
            },
        }
    }
}

impl HirLValue {
    /// The binding a store to this destination reaches at `reach`.
    fn binding_at(&self, reach: WriteReach) -> Option<RootBinding> {
        match reach {
            WriteReach::Rooted => self.root_binding(),
            WriteReach::Rebinding => match self {
                HirLValue::Local(id) => Some(RootBinding::Local(*id)),
                HirLValue::Param(id) => Some(RootBinding::Param(*id)),
                HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => None,
            },
            WriteReach::SlotBytes => match self {
                HirLValue::Local(id) => Some(RootBinding::Local(*id)),
                HirLValue::Param(id) => Some(RootBinding::Param(*id)),
                HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                    receiver.slot_bytes_binding_as_receiver()
                }
                // `*p = v` writes through the pointer; `p` itself is unchanged.
                HirLValue::Deref(_) | HirLValue::Error => None,
            },
        }
    }
}

impl HirExpr {
    /// The binding whose slot bytes a projection out of `self` lands in: none
    /// when `self` is pointer-like, since the projection then lands in the
    /// pointee. The one answer a store and an address-of both ask.
    fn slot_bytes_binding_as_receiver(&self) -> Option<RootBinding> {
        match self.ty.is_pointer_like() {
            true => None,
            false => self.root_binding(),
        }
    }

    /// The binding whose slot bytes `&self` may be used to write: a field or
    /// element projection answers like a store to it, anything else its root.
    fn slot_bytes_binding_of_address(&self) -> Option<RootBinding> {
        match self.place_step() {
            Some(PlaceStep::Field(field) | PlaceStep::SafeField(field)) => {
                field.receiver.slot_bytes_binding_as_receiver()
            }
            Some(PlaceStep::Index(access)) => access.receiver.slot_bytes_binding_as_receiver(),
            Some(PlaceStep::TupleElement(_) | PlaceStep::Deref(_) | PlaceStep::AddrOf(_))
            | None => self.root_binding(),
        }
    }
}

impl HirExprKind {
    /// What this expression writes, or [`None`] when it writes nothing itself.
    ///
    /// # Exhaustive by construction
    /// The match below names every variant and carries no wildcard arm. That is
    /// the point of the function: a new expression kind that carries an
    /// [`HirLValue`] must be classified here or the workspace stops compiling,
    /// where a per-caller `_ => None` would read as "writes nothing" and be
    /// believed.
    ///
    /// # Which way it errs
    /// Over-reporting a write only declines an optimisation. **Under**-reporting
    /// one substitutes a value, or assumes a length, that the program does not
    /// hold — which downstream becomes an unguarded out-of-bounds access. A
    /// variant whose write-behaviour is unclear therefore belongs in the
    /// [`ExprWrite::AddrOf`] arm (treat the operand as written), never in the
    /// silent one.
    pub fn write(&self) -> Option<ExprWrite<'_>> {
        match self {
            // The three stores. Their target IS the write.
            HirExprKind::Assign(a) => Some(ExprWrite::Place(&a.target)),
            HirExprKind::Compound(c) => Some(ExprWrite::Place(&c.target)),
            HirExprKind::IncDec(d) => Some(ExprWrite::Place(&d.target)),
            // The address escape: the operand's binding may be written through
            // the pointer at any later point, by anything.
            HirExprKind::AddrOf(inner) => Some(ExprWrite::AddrOf(inner)),
            // Not the unclear case this arm's neighbour warns about: a
            // prefetch stores nothing, whatever its rw operand says. `rw = 1`
            // fetches the line for ownership; the store that follows is a
            // separate expression with its own write.
            HirExprKind::Prefetch(_) => None,

            // Everything else writes nothing *at this node*, enumerated for
            // exhaustiveness: allocations produce a fresh value, refcount nodes
            // mutate a header not a binding, concurrency nodes write only inside a
            // walked body, and `Deref` is a read (`Assign` is the write).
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
            | HirExprKind::Call(_)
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
            | HirExprKind::Deref(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirAssignExpr;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn test_write_assign_reports_its_target_place() {
        let e = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(4)),
            value: Box::new(expr(HirExprKind::IntLiteral(1))),
        }));
        match e.kind.write() {
            Some(ExprWrite::Place(HirLValue::Local(id))) => assert_eq!(id.0, 4),
            other => panic!("expected the assign target, got {other:?}"),
        }
    }

    #[test]
    fn test_write_addr_of_reports_its_operand() {
        let e = expr(HirExprKind::AddrOf(Box::new(expr(HirExprKind::Local(
            LocalId::new(2),
        )))));
        match e.kind.write() {
            Some(ExprWrite::AddrOf(inner)) => {
                assert!(matches!(inner.kind, HirExprKind::Local(id) if id.0 == 2))
            }
            other => panic!("expected the address operand, got {other:?}"),
        }
    }

    #[test]
    fn test_write_a_read_through_a_place_is_not_a_write() {
        // The error case: reading `*p` or `a[i]` must not read as a write, or
        // every consumer would decline every fold. The write forms are `Assign`
        // with a `Deref` / `Index` target, which is a different node.
        let deref = expr(HirExprKind::Deref(Box::new(expr(HirExprKind::Local(
            LocalId::new(1),
        )))));
        assert!(deref.kind.write().is_none());
        let call = expr(HirExprKind::Error);
        assert!(call.kind.write().is_none());
    }

    const INLINE_RECORD: u32 = 5;
    const POINTER_RECEIVER: u32 = 6;
    const ADDRESSED: u32 = 7;

    fn local_of_type(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn field_store(receiver: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(receiver),
            index: 0,
            origin: axle_hir_core::ids::TypeId::new(1),
            bytes: axle_hir_core::verdict::AccessBytes::default(),
        }
    }

    fn pointer_type() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(axle_hir_core::ids::TypeId::new(2))))
    }

    #[test]
    fn test_binding_rebinding_ignores_a_store_through_a_field() {
        let target = field_store(local_of_type(
            INLINE_RECORD,
            HirType::User(axle_hir_core::ids::TypeId::new(3)),
        ));
        let write = ExprWrite::Place(&target);
        assert_eq!(write.binding(WriteReach::Rebinding), None);
    }

    #[test]
    fn test_binding_slot_bytes_follows_an_inline_receiver_only() {
        let inline = field_store(local_of_type(
            INLINE_RECORD,
            HirType::User(axle_hir_core::ids::TypeId::new(3)),
        ));
        let pointed = field_store(local_of_type(POINTER_RECEIVER, pointer_type()));
        assert_eq!(
            ExprWrite::Place(&inline).binding(WriteReach::SlotBytes),
            Some(RootBinding::Local(LocalId::new(INLINE_RECORD)))
        );
        assert_eq!(
            ExprWrite::Place(&pointed).binding(WriteReach::SlotBytes),
            None
        );
    }

    #[test]
    fn test_binding_rooted_follows_a_pointer_receiver_and_a_deref() {
        let pointed = field_store(local_of_type(POINTER_RECEIVER, pointer_type()));
        let deref = HirLValue::Deref(Box::new(local_of_type(ADDRESSED, pointer_type())));
        assert_eq!(
            ExprWrite::Place(&pointed).binding(WriteReach::Rooted),
            Some(RootBinding::Local(LocalId::new(POINTER_RECEIVER)))
        );
        assert_eq!(
            ExprWrite::Place(&deref).binding(WriteReach::Rooted),
            Some(RootBinding::Local(LocalId::new(ADDRESSED)))
        );
        assert_eq!(
            ExprWrite::Place(&deref).binding(WriteReach::SlotBytes),
            None
        );
    }

    #[test]
    fn test_binding_address_of_a_field_of_a_pointer_receiver_reaches_no_slot() {
        let field = expr(HirExprKind::Field(crate::expr::HirFieldExpr {
            receiver: Box::new(local_of_type(POINTER_RECEIVER, pointer_type())),
            index: 0,
            origin: axle_hir_core::ids::TypeId::new(1),
            load_attrs: axle_hir_core::verdict::LoadAbiAttrs::default(),
            bytes: axle_hir_core::verdict::AccessBytes::default(),
            receiver_storage: Default::default(),
        }));
        let write = ExprWrite::AddrOf(&field);
        assert_eq!(write.binding(WriteReach::SlotBytes), None);
        assert_eq!(
            write.binding(WriteReach::Rooted),
            Some(RootBinding::Local(LocalId::new(POINTER_RECEIVER)))
        );
    }

    #[test]
    fn test_binding_address_of_a_field_is_bare_only_at_rebinding_reach() {
        let record = local_of_type(
            INLINE_RECORD,
            HirType::User(axle_hir_core::ids::TypeId::new(3)),
        );
        let field = expr(HirExprKind::Field(crate::expr::HirFieldExpr {
            receiver: Box::new(record),
            index: 0,
            origin: axle_hir_core::ids::TypeId::new(1),
            load_attrs: axle_hir_core::verdict::LoadAbiAttrs::default(),
            bytes: axle_hir_core::verdict::AccessBytes::default(),
            receiver_storage: Default::default(),
        }));
        let write = ExprWrite::AddrOf(&field);
        assert_eq!(write.binding(WriteReach::Rebinding), None);
        assert_eq!(
            write.binding(WriteReach::SlotBytes),
            Some(RootBinding::Local(LocalId::new(INLINE_RECORD)))
        );
    }
}
