//! Whether the value of an expression is already somebody's.
//!
//! Entry: any expression. Exit: `true` for a name, a view of a place and a store, whose
//! value has a release filed elsewhere; `false` for a value that only this expression
//! holds. A pass that names a value asks first: a second name is a second release.

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// Whether the value already has an owner — a place the program
    /// holds it under, or a view of one.
    ///
    /// A name (a local, a parameter, a global, a value a lambda captured), a
    /// projection naming storage its container owns, a `Shared<T>` handle seen as its
    /// payload (the handle's object lent for one call, whose count the handle keeps),
    /// and a **store** — an `Assign`'s value belongs to its lvalue, and that store is what files the
    /// acquisition. Naming any of them again would file a second release for one
    /// value. The address of such a place (`&a`, a struct lent to a by-address
    /// parameter) is a view of it, owned by whoever owns the place; the address of an
    /// unowned value (`&make()`) is not.
    ///
    /// A block hands on what it yields: a name declared around it is the owner of the
    /// value still, where a name of the block's own gives it away with the block.
    ///
    /// A cast retypes its operand and moves nothing, so it has the operand's owner:
    /// `h as Holder`, the non-null view of a nullable `h` an `if (h != null)` arm
    /// reads, is `h`'s, and naming it would file a second release beside `h`'s own.
    pub fn already_has_an_owner(&self) -> bool {
        match &self.kind {
            HirExprKind::Cast(c) => c.kind.is_shared_payload() || c.expr.already_has_an_owner(),
            HirExprKind::AddrOf(place) => place.already_has_an_owner(),
            HirExprKind::Block(block) => block.yields_a_name_from_outside(),
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::Field(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::Global(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Assign(_) => true,
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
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
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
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
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirAssignExpr, HirLValue};
    use crate::stmt::HirBlock;

    use super::*;

    const NAME: LocalId = LocalId::new(3);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind)
    }

    fn name() -> HirExpr {
        expr(HirExprKind::Local(NAME))
    }

    fn new_value() -> HirExpr {
        expr(HirExprKind::ArrayInit(Vec::new()))
    }

    #[test]
    fn test_already_has_an_owner_for_a_name_and_the_value_of_a_store() {
        assert!(name().already_has_an_owner());
        let store = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(NAME),
            value: Box::new(new_value()),
        }));
        assert!(store.already_has_an_owner());
        assert!(!new_value().already_has_an_owner());
    }

    /// An address and a block have the owner of what they hand on.
    #[test]
    fn test_already_has_an_owner_follows_an_address_and_a_block() {
        let address_of = |place| expr(HirExprKind::AddrOf(Box::new(place)));
        assert!(address_of(name()).already_has_an_owner());
        assert!(!address_of(new_value()).already_has_an_owner());

        let block_yielding = |value| {
            let block = HirBlock::with_result(Vec::new(), value, Span::new(0, 1));
            expr(HirExprKind::Block(Box::new(block)))
        };
        assert!(block_yielding(name()).already_has_an_owner());
        assert!(!block_yielding(new_value()).already_has_an_owner());
    }
}
