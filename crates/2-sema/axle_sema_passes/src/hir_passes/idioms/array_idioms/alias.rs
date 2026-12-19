//! Buffer-provenance alias map for the `ArrayCopy` no-overlap proof.
//!
//! `@llvm.memcpy` is undefined behaviour when its `dst` / `src`
//! operands overlap. An Axle array value is a pointer, so two
//! distinct locals can name the *same* buffer (`let b = a`). Before
//! the matcher in [`super`] rewrites a `dst[i] = src[i]` loop into an
//! `ArrayCopy`, it asks this map whether the two receivers are
//! provably distinct allocations ; if not, the loop is left as a
//! plain element copy (always correct).
//!
//! The map is built once per function / lambda body (aliasing is a
//! body-local property) and is purely conservative : anything it
//! cannot prove fresh-and-distinct is assumed to alias.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::AllocationShape;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::place::addr_taken;

/// Per-array-local buffer-provenance map used to prove two
/// `ArrayCopy` receivers cannot overlap.
///
/// Each local is classified once over the whole body:
///
/// - `Origin::Fresh(id)` — initialised from a fresh, self-contained
///   array allocation (`ArrayRepeat` / `NewArray` / `ArrayInit`)
///   and never reassigned. Two locals with **different** `Fresh` ids
///   are provably distinct buffers.
/// - `Origin::AliasOf(other)` — initialised as a bare rebind
///   `let b = a`; resolves transitively to `a`'s origin.
/// - absent / [`Origin::Unknown`] — initialised from anything else
///   (a call, a field, a parameter), or reassigned anywhere in the
///   body. Treated as possibly aliasing every other buffer.
pub(in crate::hir_passes) struct AliasMap {
    origins: HashMap<LocalId, Origin>,
    /// The fresh locals named only as an indexed receiver (or for their
    /// length) until one escape, and not at all after it.
    unshared: HashSet<LocalId>,
}

/// Which fresh allocation of the body a buffer is: two locals backed by buffers
/// with different numbers are distinct allocations.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FreshBuffer {
    number: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Fresh(FreshBuffer),
    AliasOf(LocalId),
    Unknown,
}

impl AliasMap {
    /// Build the map for one function / lambda body.
    pub(in crate::hir_passes) fn build(body: &HirBlock) -> Self {
        let mut b = AliasBuilder {
            origins: HashMap::new(),
            reassigned: Vec::new(),
            next_fresh: 0,
        };
        b.visit_block(body);

        // A reassigned local can hold any buffer at the copy site, so
        // collapse it to Unknown regardless of its declared origin.
        for id in &b.reassigned {
            b.origins.insert(*id, Origin::Unknown);
        }

        // A local whose address is handed out is rebindable with no syntactic
        // store — `&a` then `*p = other` leaves `a` naming a buffer this map
        // never saw — and the scan above reads assignment targets only.
        // Collapsing is conservative: an unproven origin declines the idiom, a
        // stale `Fresh` admits a memcpy overlap.
        for local in addr_taken::collect(body).locals {
            b.origins.insert(local, Origin::Unknown);
        }

        let mut order = UseOrder::default();
        order.visit_block(body);
        let unshared = b
            .origins
            .iter()
            .filter(|(id, origin)| {
                matches!(origin, Origin::Fresh(_))
                    && !matches!(order.state.get(id), Some(UseState::Disqualified))
            })
            .map(|(id, _)| *id)
            .collect();
        AliasMap {
            origins: b.origins,
            unshared,
        }
    }

    /// `true` when `local` is a fresh allocation that, in the body's order, is
    /// named only as an indexed receiver or for its length until at most one
    /// other use — its escape — after which it is named no more. Until that
    /// escape no other binding, field or argument holds its buffer.
    pub(super) fn unshared_until_escape(&self, local: LocalId) -> bool {
        self.unshared.contains(&local)
    }

    /// Resolve a local to its root fresh-allocation id, following
    /// `AliasOf` rebinds. Returns `None` when the local has no proven
    /// fresh origin (unknown or reassigned), in which case it must be
    /// assumed to alias.
    fn root_fresh(&self, local: LocalId) -> Option<FreshBuffer> {
        match self.origins.get(&local)? {
            Origin::Fresh(buffer) => Some(*buffer),
            Origin::AliasOf(parent) => self.root_fresh(*parent),
            Origin::Unknown => None,
        }
    }

    /// `true` when `a` and `b` are provably backed by distinct
    /// allocations — both root to a `Fresh` origin and those roots
    /// differ. Any unproven side returns `false` (assume aliasing).
    pub(in crate::hir_passes) fn provably_distinct(&self, a: LocalId, b: LocalId) -> bool {
        match (self.root_fresh(a), self.root_fresh(b)) {
            (Some(ra), Some(rb)) => ra != rb,
            _ => false,
        }
    }
}

/// Walks the body once to seed [`AliasMap`].
struct AliasBuilder {
    origins: HashMap<LocalId, Origin>,
    reassigned: Vec<LocalId>,
    next_fresh: u32,
}

impl HirVisit for AliasBuilder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let origin = match decl.init.as_ref() {
                // Only a bare allocation is fresh: the idioms were proven
                // against that shape, so a cast over one keeps the origin
                // `Unknown`.
                Some(init) if init.allocation_shape() == Some(AllocationShape::ArrayBuffer) => {
                    let buffer = FreshBuffer {
                        number: self.next_fresh,
                    };
                    self.next_fresh += 1;
                    Origin::Fresh(buffer)
                }
                Some(init) => match peel_local(init) {
                    Some(parent) => Origin::AliasOf(parent),
                    None => Origin::Unknown,
                },
                None => Origin::Unknown,
            };
            self.origins.insert(decl.local, origin);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Any write to a local — a top-level assign, one nested in a
        // sub-expression (`foo(a = other)`), or a `Compound` / `IncDec` target —
        // collapses it to `Unknown`, since it may hold any buffer at the copy
        // site. A statement-only scan would keep a stale `Fresh` and admit an
        // overlap.
        if let Some(HirLValue::Local(dst)) = expr.lvalue_write_target() {
            self.reassigned.push(*dst);
        }
        walk_hir_expr(self, expr);
    }
}

/// Where a local stands in the body's order of uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UseState {
    /// Named so far only as an indexed receiver or for its length.
    Accessed,
    /// Named once otherwise — its escape.
    Escaped,
    /// Named after its escape, or escaped twice.
    Disqualified,
}

/// Walks the body in order and classifies every use of every local.
#[derive(Default)]
struct UseOrder {
    state: HashMap<LocalId, UseState>,
}

impl UseOrder {
    fn accessed(&mut self, local: LocalId) {
        let next = match self.state.get(&local) {
            None | Some(UseState::Accessed) => UseState::Accessed,
            Some(UseState::Escaped | UseState::Disqualified) => UseState::Disqualified,
        };
        self.state.insert(local, next);
    }

    fn escaped(&mut self, local: LocalId) {
        let next = match self.state.get(&local) {
            None | Some(UseState::Accessed) => UseState::Escaped,
            Some(UseState::Escaped | UseState::Disqualified) => UseState::Disqualified,
        };
        self.state.insert(local, next);
    }
}

impl HirVisit for UseOrder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Index(i) = &expr.kind {
            if let HirExprKind::Local(local) = i.receiver.kind {
                self.accessed(local);
                self.visit_expr(&i.idx);
                return;
            }
        }

        if let HirExprKind::ArrayLen(l) = &expr.kind {
            if let HirExprKind::Local(local) = l.receiver.kind {
                self.accessed(local);
                return;
            }
        }

        if let HirExprKind::Local(local) = expr.kind {
            self.escaped(local);
            return;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Index { receiver, idx, .. } = lvalue {
            if let HirExprKind::Local(local) = receiver.kind {
                self.accessed(local);
                self.visit_expr(idx);
                return;
            }
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Peel `Cast` / re-bind wrappers to the bare source local of an
/// alias init (`let b = a` / `let b = a as T`). `None` for any other
/// init shape.
pub(super) fn peel_local(init: &HirExpr) -> Option<LocalId> {
    match &init.kind {
        HirExprKind::Local(id) => Some(*id),
        HirExprKind::Cast(c) => peel_local(&c.expr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{GlobalId, HirNodeId};
    use axle_hir_core::ops::{CastKind, IncDecOp};
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
    use axle_hir_core::verdict::FillElision;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{HirAssignExpr, HirCastExpr, HirExpr, HirIncDecExpr};
    use axle_hir::stmt::{HirStmt, HirVariableDecl};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn arr_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(8),
        }
    }

    fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    /// A fresh `i32[8]` allocation (`ArrayRepeat`) — a self-contained
    /// buffer no prior binding can alias.
    fn fresh_array_init() -> HirExpr {
        expr(
            HirExprKind::ArrayRepeat {
                value: Box::new(expr(HirExprKind::IntLiteral(0), HirType::I32)),
                count: Box::new(expr(HirExprKind::IntLiteral(8), HirType::I64)),
                fill_elision: FillElision::Written,
                strategy: HirAllocStrategy::default(),
                fill_byte: None,
                headered: false,
                count_proof: Default::default(),
                data_init: Default::default(),
            },
            arr_ty(),
        )
    }

    fn decl(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: arr_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)), arr_ty())
    }

    /// Two locals each bound to an independent fresh allocation are
    /// provably distinct — the memcpy idiom is legal between them.
    #[test]
    fn test_alias_two_fresh_allocations_provably_distinct() {
        let body = HirBlock::new(
            vec![decl(0, fresh_array_init()), decl(1, fresh_array_init())],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(m.provably_distinct(LocalId::new(0), LocalId::new(1)));
    }

    /// `let b = a` makes `b` alias `a`'s buffer — never provably
    /// distinct, so the memcpy idiom must be rejected.
    #[test]
    fn test_alias_rebind_is_not_distinct() {
        let body = HirBlock::new(
            vec![decl(0, fresh_array_init()), decl(1, local_read(0))],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(!m.provably_distinct(LocalId::new(0), LocalId::new(1)));
        // A buffer is never distinct from itself either.
        assert!(!m.provably_distinct(LocalId::new(0), LocalId::new(0)));
    }

    /// A local reassigned anywhere in the body collapses to Unknown:
    /// it could hold any buffer at the copy site, so it is assumed to
    /// alias even though its declared init was a fresh allocation.
    #[test]
    fn test_alias_reassigned_local_collapses_to_unknown() {
        let reassign = HirStmt::new(
            HirStmtKind::Expression(expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(local_read(1)),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, fresh_array_init()),
                reassign,
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(!m.provably_distinct(LocalId::new(0), LocalId::new(1)));
    }

    /// A rebind nested in a sub-expression (`a = (b = c)`) must still
    /// collapse the inner target `b` to Unknown — the write-detection
    /// walks sub-expressions, not only top-level `Expression(Assign)`.
    #[test]
    fn test_alias_subexpression_rebind_collapses_to_unknown() {
        let inner = expr(
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(local_read(2)),
            }),
            HirType::Unit,
        );
        let outer = HirStmt::new(
            HirStmtKind::Expression(expr(
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(0)),
                    value: Box::new(inner),
                }),
                HirType::Unit,
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, fresh_array_init()),
                decl(2, fresh_array_init()),
                outer,
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        // `1` was rebound inside a sub-expression → Unknown → not distinct.
        assert!(!m.provably_distinct(LocalId::new(1), LocalId::new(2)));
    }

    /// `&a` hands out a channel that can rebind `a` with no assignment
    /// anywhere in the body, so `a` may name any buffer at the copy site.
    ///
    /// The write scan cannot see it: an address-of names an operand, not a
    /// destination, so `lvalue_write_target` answers `None` and the `Fresh`
    /// origin survives. Without the address-taken collapse the two locals
    /// read as provably distinct and `ArrayCopy` lowers to an
    /// `@llvm.memcpy` that may be handed two names for one buffer —
    /// undefined behaviour.
    #[test]
    fn test_alias_address_taken_local_collapses_to_unknown() {
        let take = HirStmt::new(
            HirStmtKind::Expression(expr(
                HirExprKind::AddrOf(Box::new(local_read(0))),
                HirType::HeapOwned(Box::new(arr_ty())),
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, fresh_array_init()),
                take,
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(
            !m.provably_distinct(LocalId::new(0), LocalId::new(1)),
            "a local whose address is handed out has no provable origin"
        );
    }

    /// The other half: an address taken of a *different* local leaves the
    /// pair provable. Without it the guard above would pass on a collapse
    /// that swallowed every local, which proves nothing.
    #[test]
    fn test_alias_address_taken_elsewhere_leaves_the_pair_distinct() {
        let take = HirStmt::new(
            HirStmtKind::Expression(expr(
                HirExprKind::AddrOf(Box::new(local_read(2))),
                HirType::HeapOwned(Box::new(arr_ty())),
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, fresh_array_init()),
                decl(2, fresh_array_init()),
                take,
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(m.provably_distinct(LocalId::new(0), LocalId::new(1)));
    }

    /// `let c = b` with `b = a` resolves through both rebinds to `a`'s fresh
    /// buffer: `c` is distinct from a later fresh allocation and shares `a`'s root.
    #[test]
    fn test_alias_rebind_chain_resolves_to_the_root_fresh_buffer() {
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, local_read(0)),
                decl(2, local_read(1)),
                decl(3, fresh_array_init()),
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(m.provably_distinct(LocalId::new(2), LocalId::new(3)));
        assert!(!m.provably_distinct(LocalId::new(2), LocalId::new(0)));
    }

    /// `let b = a as T` is a rebind of `a` through the cast, so `b` takes `a`'s
    /// buffer and is distinct from the fresh sibling only.
    #[test]
    fn test_alias_cast_rebind_resolves_to_its_source_buffer() {
        let cast = expr(
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(local_read(0)),
                to: arr_ty(),
                kind: CastKind::Reinterpret,
                signedness: ScalarSignedness::default(),
                narrowing_fit: Default::default(),
            }),
            arr_ty(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, cast),
                decl(2, fresh_array_init()),
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(m.provably_distinct(LocalId::new(1), LocalId::new(2)));
        assert!(!m.provably_distinct(LocalId::new(1), LocalId::new(0)));
    }

    /// A local initialised from something that is neither a fresh allocation nor
    /// a rebind has no proven origin, so it is never provably distinct, while a
    /// fresh pair beside it still is.
    #[test]
    fn test_alias_unknown_source_is_never_provably_distinct() {
        let from_global = expr(HirExprKind::Global(GlobalId::new(0)), arr_ty());
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, from_global),
                decl(2, fresh_array_init()),
            ],
            sp(),
        );
        let m = AliasMap::build(&body);
        assert!(m.provably_distinct(LocalId::new(0), LocalId::new(2)));
        assert!(!m.provably_distinct(LocalId::new(1), LocalId::new(2)));
    }

    /// `a++` writes the local's buffer slot, so the local may hold any buffer at
    /// the copy site and collapses to unknown. The body without the increment is
    /// the control: the same pair is distinct there.
    #[test]
    fn test_alias_increment_of_a_local_collapses_it_to_unknown() {
        let untouched = HirBlock::new(
            vec![decl(0, fresh_array_init()), decl(1, fresh_array_init())],
            sp(),
        );
        assert!(AliasMap::build(&untouched).provably_distinct(LocalId::new(0), LocalId::new(1)));
        let bump = HirStmt::new(
            HirStmtKind::Expression(expr(
                HirExprKind::IncDec(HirIncDecExpr {
                    exactness: Default::default(),
                    target: HirLValue::Local(LocalId::new(0)),
                    op: IncDecOp::PostInc,
                }),
                HirType::I64,
            )),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, fresh_array_init()),
                bump,
            ],
            sp(),
        );
        assert!(!AliasMap::build(&body).provably_distinct(LocalId::new(0), LocalId::new(1)));
    }

    /// A fresh array named by one use stays unshared until that escape, and a
    /// second use after the escape ends the window: the second escape disqualifies.
    #[test]
    fn test_alias_second_escape_ends_the_unshared_window() {
        let once = HirBlock::new(
            vec![decl(0, fresh_array_init()), decl(1, local_read(0))],
            sp(),
        );
        assert!(AliasMap::build(&once).unshared_until_escape(LocalId::new(0)));
        let twice = HirBlock::new(
            vec![
                decl(0, fresh_array_init()),
                decl(1, local_read(0)),
                decl(2, local_read(0)),
            ],
            sp(),
        );
        assert!(!AliasMap::build(&twice).unshared_until_escape(LocalId::new(0)));
    }
}
