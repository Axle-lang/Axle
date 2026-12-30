//! Family projection views over the flat [`HirExprKind`].
//!
//! `HirExprKind` is flat (no nesting at construction). A pass that only
//! handles one family still wants to take a typed argument and match it
//! exhaustively — that is what a *borrow view* gives: [`HirExpr::as_place`]
//! returns a [`PlaceRef`] borrowing the place variants' payloads, so a
//! place-only helper is `fn(p: PlaceRef)` and matches `PlaceRef` with no
//! catch-all. Adding a place variant to [`HirExprKind`] forces it to be
//! added here (and to [`super::family`]) before the crate builds.
//!
//! The `as_*` projections carry `#[allow(clippy::wildcard_enum_match_arm)]`:
//! the trailing `_ => None` is the *non-family* case, the one place a
//! controlled wildcard is correct (it pairs with the exhaustive positive
//! arms, which the build still checks).

use axle_hir_core::ids::{GlobalId, LocalId, ParamId, StringId, TypeId};
use axle_hir_core::positions::FieldIndex;

use super::{
    HirAllocation, HirArenaAllocation, HirArithBinary, HirAssignExpr, HirBitBinary, HirCmpBinary,
    HirCompoundExpr, HirConditional, HirExpr, HirExprKind, HirFieldExpr, HirIncDecExpr,
    HirIndexExpr, HirLogicBinary, HirMatch, HirMatchType, HirNullCoalesce, HirRangeBinary,
    HirUnaryExpr,
};
use crate::stmt::HirBlock;

/// Borrowed view of a place-read expression — the family projected by
/// [`HirExpr::as_place`]. Matching it is exhaustive over the place variants
/// (no wildcard), so a new place variant breaks every consumer until handled.
#[derive(Debug, Clone, Copy)]
pub enum PlaceRef<'a> {
    /// `Local` — a local binding read.
    Local(&'a LocalId),
    /// `Param` — a parameter read.
    Param(&'a ParamId),
    /// `Global` — a top-level binding read.
    Global(&'a GlobalId),
    /// `Field` — `receiver.field`.
    Field(&'a HirFieldExpr),
    /// `SafeField` — `receiver?.field`.
    SafeField(&'a HirFieldExpr),
    /// `Index` — `receiver[idx]`.
    Index(&'a HirIndexExpr),
    /// `ScopedPath` — `Namespace::name`.
    ScopedPath {
        /// The namespace type id.
        namespace: &'a TypeId,
        /// The member name.
        name: &'a str,
    },
    /// `SelfExpr` — the `self` receiver.
    SelfExpr,
    /// `TupleAccess` — `tuple.N`.
    TupleAccess {
        /// The tuple value.
        base: &'a HirExpr,
        /// The element index.
        index: FieldIndex,
    },
}

impl HirExpr {
    /// The [`PlaceRef`] view when `self` is a place read; `None` otherwise.
    /// Lets a place-only pass take `PlaceRef` and match it exhaustively
    /// instead of threading a generic `&HirExpr`.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_place(&self) -> Option<PlaceRef<'_>> {
        match &self.kind {
            HirExprKind::Local(id) => Some(PlaceRef::Local(id)),
            HirExprKind::Param(id) => Some(PlaceRef::Param(id)),
            HirExprKind::Global(id) => Some(PlaceRef::Global(id)),
            HirExprKind::Field(f) => Some(PlaceRef::Field(f)),
            HirExprKind::SafeField(f) => Some(PlaceRef::SafeField(f)),
            HirExprKind::Index(i) => Some(PlaceRef::Index(i)),
            HirExprKind::ScopedPath { namespace, name } => {
                Some(PlaceRef::ScopedPath { namespace, name })
            }
            HirExprKind::SelfExpr => Some(PlaceRef::SelfExpr),
            HirExprKind::TupleAccess { base, index } => Some(PlaceRef::TupleAccess {
                base,
                index: *index,
            }),
            // Non-place: the controlled wildcard (see module docs).
            _ => None,
        }
    }

    /// Whether a call argument reads a place the caller still holds afterwards,
    /// as opposed to a temporary: a binding, a field, an element, `self`.
    ///
    /// Looks through what coercion into the parameter's slot wraps around the
    /// read: a cast, the address read of a struct, and the box a `Trait`
    /// slot is given (told from a written `new C(place)` by the box taking its
    /// operand's own span).
    pub fn is_held_place(&self) -> bool {
        self.held_place().is_some()
    }

    /// The place [`Self::is_held_place`] finds under the coercion, typed as the
    /// caller holds it: an `i32` boxed into a `Trait` slot is still an
    /// `i32` the caller keeps.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn held_place(&self) -> Option<&HirExpr> {
        match &self.kind {
            HirExprKind::Cast(cast) => cast.expr.held_place(),
            HirExprKind::Deref(inner) => inner.held_place(),
            HirExprKind::HeapAlloc(HirAllocation { args, .. }) => match args.as_slice() {
                [operand] if operand.span == self.span => operand.held_place(),
                _ => None,
            },
            _ => self.as_place().map(|_| self),
        }
    }

    /// Whether `self` names one buffer, the same one however often it is
    /// evaluated: a binding, `self` or a global, reached through fields,
    /// tuple elements and casts. A pass that evaluates a receiver once where
    /// the program evaluates it per element asks this first — a call would
    /// run once instead of once per element, and an index could read a slot
    /// the loop rewrites.
    pub fn names_one_buffer(&self) -> bool {
        if let HirExprKind::Cast(c) = &self.kind {
            return c.expr.names_one_buffer();
        }
        match self.as_place() {
            Some(
                PlaceRef::Local(_) | PlaceRef::Param(_) | PlaceRef::SelfExpr | PlaceRef::Global(_),
            ) => true,
            Some(PlaceRef::Field(f) | PlaceRef::SafeField(f)) => f.receiver.names_one_buffer(),
            Some(PlaceRef::TupleAccess { base, .. }) => base.names_one_buffer(),
            Some(PlaceRef::Index(_) | PlaceRef::ScopedPath { .. }) | None => false,
        }
    }

    /// The [`ControlFlowRef`] view when `self` is control flow in value
    /// position; `None` otherwise. Lets a control-flow-only pass match the
    /// five control-flow variants exhaustively instead of enumerating every
    /// other `HirExprKind` variant just to ignore it.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_control_flow(&self) -> Option<ControlFlowRef<'_>> {
        match &self.kind {
            HirExprKind::Block(b) => Some(ControlFlowRef::Block(b)),
            HirExprKind::Ternary(c) => Some(ControlFlowRef::Ternary(c)),
            HirExprKind::Match(m) => Some(ControlFlowRef::Match(m)),
            HirExprKind::NullCoalesce(n) => Some(ControlFlowRef::NullCoalesce(n)),
            HirExprKind::MatchType(m) => Some(ControlFlowRef::MatchType(m)),
            _ => None,
        }
    }
}

impl HirExpr {
    /// The [`LiteralRef`] view when `self` is a primitive literal; `None`
    /// otherwise. Lets a literal-only pass match the six literal kinds
    /// exhaustively instead of enumerating every other variant.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_literal(&self) -> Option<LiteralRef> {
        match &self.kind {
            HirExprKind::IntLiteral(v) => Some(LiteralRef::Int(*v)),
            HirExprKind::FloatLiteral(v) => Some(LiteralRef::Float(*v)),
            HirExprKind::BoolLiteral(v) => Some(LiteralRef::Bool(*v)),
            HirExprKind::CharLiteral(v) => Some(LiteralRef::Char(*v)),
            HirExprKind::StringLiteral(id) => Some(LiteralRef::Str(*id)),
            HirExprKind::NullLiteral => Some(LiteralRef::Null),
            _ => None,
        }
    }
}

/// Value view of a primitive literal (every payload is `Copy`) — the family
/// projected by [`HirExpr::as_literal`]. Exhaustive over the six literals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LiteralRef {
    /// `IntLiteral`. `i128` because a source literal is carried before its type
    /// is known, and no 64-bit integer holds both `i64::MIN` and `u64::MAX`.
    Int(i128),
    /// `FloatLiteral`.
    Float(f64),
    /// `BoolLiteral`.
    Bool(bool),
    /// `CharLiteral`.
    Char(char),
    /// `StringLiteral` — interned id.
    Str(StringId),
    /// `NullLiteral`.
    Null,
}

impl LiteralRef {
    /// The `i64` payload when this literal is an [`LiteralRef::Int`],
    /// else `None`. The single match on the `Int` variant, so both the
    /// literal-projection path ([`HirExpr::as_literal`]) and the
    /// integer-shortcut ([`HirExpr::as_int_literal`]) extract an integer
    /// literal through one place.
    pub fn as_int(self) -> Option<i128> {
        match self {
            LiteralRef::Int(v) => Some(v),
            LiteralRef::Float(_)
            | LiteralRef::Bool(_)
            | LiteralRef::Char(_)
            | LiteralRef::Str(_)
            | LiteralRef::Null => None,
        }
    }

    /// `true` when the value is all zero bits in memory: a buffer filled with it
    /// reads the same as one the allocator zeroed. A string is a pointer to
    /// interned text, never null; a negative zero has its sign bit set.
    pub fn is_all_zero_bits(self) -> bool {
        match self {
            LiteralRef::Int(value) => value == 0,
            LiteralRef::Float(value) => value == 0.0 && !value.is_sign_negative(),
            LiteralRef::Bool(value) => !value,
            LiteralRef::Char(value) => value == '\0',
            LiteralRef::Null => true,
            LiteralRef::Str(_) => false,
        }
    }
}

/// Borrowed view of a control-flow-in-value-position expression — the
/// family projected by [`HirExpr::as_control_flow`]. Matching it is
/// exhaustive over the five control-flow variants (no wildcard).
#[derive(Debug, Clone, Copy)]
pub enum ControlFlowRef<'a> {
    /// `Block` — a block whose tail is its value.
    Block(&'a HirBlock),
    /// `Ternary` — `c ? a : b` (also the lowered form of a value-position
    /// `if`).
    Ternary(&'a HirConditional),
    /// `Match` — a `match` expression.
    Match(&'a HirMatch),
    /// `NullCoalesce` — `a ?? b`.
    NullCoalesce(&'a HirNullCoalesce),
    /// `MatchType` — a compile-time `match type` switch. It folds to the
    /// chosen arm where the scrutinee is concrete, but survives in a generic
    /// body until instantiation; its arm bodies are value-out branches like a
    /// `Match`'s, so a value-flow walk must reach them.
    MatchType(&'a HirMatchType),
}

impl ControlFlowRef<'_> {
    /// Invoke `f` on every sub-expression that becomes the value through a
    /// runtime branch choice — the `Match` arms, the `MatchType` arms, the
    /// `Ternary` branches, the `??` operands. These are the positions a value flows
    /// out of: the conditional's value is whichever of them ran, so an escape /
    /// arena analysis marks every one of them when the conditional itself reaches
    /// an escape position, and none of them when it does not. A `Block`'s tail result is *not* reported here; it is handled
    /// at the block level by the walkers. The argument is already a
    /// `ControlFlowRef`, so there is nothing to project away — the caller
    /// projected once via [`HirExpr::as_control_flow`].
    ///
    /// A second consumer of this same classifier — `expr_can_break` in
    /// [`crate::query::control_flow`] — also matches `ControlFlowRef`
    /// exhaustively (the break-reachability walk). Both routing through the
    /// closed `ControlFlowRef` enum is what keeps them synchronised: a new
    /// control-flow variant breaks both matches at compile time. That walk
    /// searches a wider position set (a `Block`'s statements and a `Match`
    /// arm's `guard`), because a `break` can sit where a *value* never
    /// flows out; an escape analysis must not treat those extra positions
    /// as escape points, which is why `for_each_branch` keeps the
    /// narrower value-out set.
    pub fn for_each_branch(self, mut f: impl FnMut(&HirExpr)) {
        match self {
            ControlFlowRef::Ternary(c) => {
                f(&c.then_expr);
                f(&c.else_expr);
            }
            ControlFlowRef::Match(m) => {
                for arm in &m.arms {
                    f(&arm.body);
                }
            }
            ControlFlowRef::MatchType(m) => {
                for arm in &m.arms {
                    f(&arm.body);
                }
            }
            ControlFlowRef::NullCoalesce(nc) => {
                f(&nc.lhs);
                f(&nc.rhs);
            }
            ControlFlowRef::Block(_) => {}
        }
    }
}

impl HirExpr {
    /// Invoke `f` on every sub-expression `self` yields as its value, one level
    /// down: the branches of [`ControlFlowRef::for_each_branch`], and the tail of a
    /// value block. `false` when `self` is an ordinary value, which the caller then
    /// judges as a leaf.
    ///
    /// The tail is what separates this from `for_each_branch`: `match k { _ => { b } }`
    /// yields `b`, so a walk over returned values must descend the block, while an
    /// escape walk meets the tail at the block itself.
    pub fn for_each_value_out(&self, mut f: impl FnMut(&HirExpr)) -> bool {
        let Some(control_flow) = self.as_control_flow() else {
            return false;
        };
        control_flow.for_each_branch(&mut f);
        if let ControlFlowRef::Block(block) = control_flow {
            block.result.iter().for_each(|tail| f(tail));
        }
        true
    }

    /// The [`OperatorRef`] view when `self` is an operator expression;
    /// `None` otherwise.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_operator(&self) -> Option<OperatorRef<'_>> {
        match &self.kind {
            HirExprKind::ArithBinary(b) => Some(OperatorRef::Arith(b)),
            HirExprKind::CmpBinary(b) => Some(OperatorRef::Cmp(b)),
            HirExprKind::LogicBinary(b) => Some(OperatorRef::Logic(b)),
            HirExprKind::BitBinary(b) => Some(OperatorRef::Bit(b)),
            HirExprKind::RangeBinary(b) => Some(OperatorRef::Range(b)),
            HirExprKind::StringConcat { parts } => Some(OperatorRef::StringConcat(parts)),
            HirExprKind::Unary(u) => Some(OperatorRef::Unary(u)),
            _ => None,
        }
    }

    /// The [`MutationRef`] view when `self` is a store expression; `None`
    /// otherwise.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_mutation(&self) -> Option<MutationRef<'_>> {
        match &self.kind {
            HirExprKind::Assign(a) => Some(MutationRef::Assign(a)),
            HirExprKind::Compound(c) => Some(MutationRef::Compound(c)),
            HirExprKind::IncDec(d) => Some(MutationRef::IncDec(d)),
            _ => None,
        }
    }

    /// The [`ObjectAllocRef`] view when `self` constructs one object through
    /// `new`, in whichever tier sema routed it; `None` otherwise.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_object_alloc(&self) -> Option<ObjectAllocRef<'_>> {
        match &self.kind {
            HirExprKind::HeapAlloc(a) => Some(ObjectAllocRef::Heap(a)),
            HirExprKind::StackAlloc(a) => Some(ObjectAllocRef::Stack(a)),
            HirExprKind::SharedAlloc(a) => Some(ObjectAllocRef::Shared(a)),
            HirExprKind::ArenaAlloc(a) => Some(ObjectAllocRef::Arena(a)),
            _ => None,
        }
    }

    /// The elements of an array literal (`[a, b, c]`), in either of its two
    /// forms, the fixed-size value and the headered `T[]` buffer; `None` for
    /// any other expression. A spread (`ArrayConcat`) is not a literal: its
    /// length is the sum of its operands', known only at run time.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn as_array_literal(&self) -> Option<&[HirExpr]> {
        match &self.kind {
            HirExprKind::ArrayInit(elements) | HirExprKind::HeapArrayInit { elements, .. } => {
                Some(elements)
            }
            _ => None,
        }
    }
}

/// Borrowed view of a `new T(..)` object construction, one variant per tier,
/// the family projected by [`HirExpr::as_object_alloc`]. Exhaustive over the
/// four allocation variants, so a consumer never lists the tiers itself.
#[derive(Debug, Clone, Copy)]
pub enum ObjectAllocRef<'a> {
    /// `HeapAlloc` — an owned object on the heap.
    Heap(&'a HirAllocation),
    /// `StackAlloc` — an object promoted to the frame.
    Stack(&'a HirAllocation),
    /// `SharedAlloc` — a refcounted `Shared<T>` object.
    Shared(&'a HirAllocation),
    /// `ArenaAlloc` — an object bumped from the frame's arena.
    Arena(&'a HirArenaAllocation),
}

/// Borrowed view of an operator expression — the family projected by
/// [`HirExpr::as_operator`]. Exhaustive over the seven operator variants.
#[derive(Debug, Clone, Copy)]
pub enum OperatorRef<'a> {
    /// `ArithBinary` — `+ - * / %`.
    Arith(&'a HirArithBinary),
    /// `CmpBinary` — `== != < <= > >=`.
    Cmp(&'a HirCmpBinary),
    /// `LogicBinary` — `&& ||`.
    Logic(&'a HirLogicBinary),
    /// `BitBinary` — `& | ^ << >>`.
    Bit(&'a HirBitBinary),
    /// `RangeBinary` — `lo..hi` / `lo..=hi`.
    Range(&'a HirRangeBinary),
    /// `StringConcat` — the concatenated `String`-typed parts.
    StringConcat(&'a [HirExpr]),
    /// `Unary` — `- ! ~`.
    Unary(&'a HirUnaryExpr),
}

/// Borrowed view of a store expression — the family projected by
/// [`HirExpr::as_mutation`]. Exhaustive over the three mutation variants.
#[derive(Debug, Clone, Copy)]
pub enum MutationRef<'a> {
    /// `Assign` — `x = v`.
    Assign(&'a HirAssignExpr),
    /// `Compound` — `x += v` / `x &= v` / …
    Compound(&'a HirCompoundExpr),
    /// `IncDec` — `x++` / `--x`.
    IncDec(&'a HirIncDecExpr),
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirMatchArm, HirMatchTypeArm, HirMatchTypePattern};
    use crate::pattern::HirPattern;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn count_branches(e: &HirExpr) -> usize {
        let cf = e.as_control_flow().expect("expected control flow");
        let mut n = 0;
        cf.for_each_branch(|_| n += 1);
        n
    }

    #[test]
    fn test_for_each_branch_ternary_collects_two_branches() {
        let c = HirConditional {
            cond: Box::new(lit(1)),
            then_expr: Box::new(lit(2)),
            else_expr: Box::new(lit(3)),
        };
        // `cond` is excluded — only `then` / `else` are value-out branches.
        assert_eq!(count_branches(&wrap(HirExprKind::Ternary(c))), 2);
    }

    #[test]
    fn test_for_each_branch_match_collects_one_body_per_arm() {
        let arm = |b| HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: b,
            span: Span::dummy(),
        };
        let m = HirMatch {
            scrutinee: Box::new(lit(0)),
            arms: vec![arm(lit(1)), arm(lit(2)), arm(lit(3))],
        };
        assert_eq!(count_branches(&wrap(HirExprKind::Match(m))), 3);
    }

    #[test]
    fn test_for_each_branch_match_type_collects_one_body_per_arm() {
        let arm = |b| HirMatchTypeArm {
            pattern: HirMatchTypePattern::Wildcard,
            body: b,
            unsupported: None,
        };
        let m = HirMatchType {
            scrutinee_ty: HirType::I32,
            arms: vec![arm(lit(1)), arm(lit(2))],
        };
        // Each `match type` arm body is a value-out branch, like a `Match`.
        assert_eq!(count_branches(&wrap(HirExprKind::MatchType(m))), 2);
    }

    #[test]
    fn test_for_each_branch_null_coalesce_collects_both_operands() {
        let nc = HirNullCoalesce {
            lhs: Box::new(lit(1)),
            rhs: Box::new(lit(2)),
            branchless: false,
        };
        assert_eq!(count_branches(&wrap(HirExprKind::NullCoalesce(nc))), 2);
    }

    #[test]
    fn test_for_each_branch_block_collects_nothing() {
        // A block's tail is handled at the block level, not reported as a
        // value-out branch here (the escape invariant).
        let block = HirBlock::with_result(vec![], lit(7), Span::dummy());
        assert_eq!(
            count_branches(&wrap(HirExprKind::Block(Box::new(block)))),
            0
        );
    }

    /// The integers `e` yields one level down, or `None` when it is a leaf.
    fn values_out(e: &HirExpr) -> Option<Vec<i128>> {
        let mut found = Vec::new();
        let descended = e.for_each_value_out(|value| found.extend(value.as_int_literal()));
        descended.then_some(found)
    }

    #[test]
    fn test_for_each_value_out_leaf_is_left_to_the_caller() {
        assert_eq!(values_out(&lit(1)), None);
    }

    #[test]
    fn test_for_each_value_out_choice_yields_its_branches_and_not_its_condition() {
        let choice = wrap(HirExprKind::Ternary(HirConditional {
            cond: Box::new(lit(1)),
            then_expr: Box::new(lit(2)),
            else_expr: Box::new(lit(3)),
        }));
        assert_eq!(values_out(&choice), Some(vec![2, 3]));
    }

    #[test]
    fn test_for_each_value_out_block_yields_its_tail() {
        let block = HirBlock::with_result(vec![], lit(7), Span::dummy());
        let block = wrap(HirExprKind::Block(Box::new(block)));
        assert_eq!(values_out(&block), Some(vec![7]));
    }

    #[test]
    fn test_for_each_value_out_block_without_a_tail_yields_nothing() {
        let block = HirBlock::new(vec![], Span::dummy());
        let block = wrap(HirExprKind::Block(Box::new(block)));
        assert_eq!(values_out(&block), Some(vec![]));
    }

    #[test]
    fn test_as_control_flow_on_non_control_flow_is_none() {
        assert!(lit(0).as_control_flow().is_none());
    }

    #[test]
    fn test_as_place_on_operator_is_none() {
        assert!(lit(0).as_place().is_none());
    }

    #[test]
    fn test_as_literal_on_self_is_none() {
        assert!(wrap(HirExprKind::SelfExpr).as_literal().is_none());
    }

    #[test]
    fn test_as_literal_on_int_is_some() {
        assert_eq!(lit(5).as_literal(), Some(LiteralRef::Int(5)));
    }
}
