//! The buffer a fill loop is looked for: a `let buffer = T[N](0)` or a
//! `let buffer = new T[count]` whose zeroing a loop could replace, and its
//! element count in the terms a loop bound is matched against.

use axle_common::DataInit;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary, RootBinding};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use crate::hir_analyses::alloc_routing::array_repeat_freed_when_uninit;

/// How many elements a fresh buffer has, in the terms a fill loop's bound can be
/// matched against.
#[derive(Clone, Copy)]
pub(super) enum FillCount {
    /// A non-negative literal `N`.
    Literal(i128),
    /// A scalar the allocation reads bare (`new T[n]`). Sound as a loop bound
    /// only while nothing between the allocation and the loop writes it, which
    /// the callers check through [`Self::binding`].
    Binding(RootBinding),
}

impl FillCount {
    /// The binding the count is read from, when it is not a literal.
    pub(super) fn binding(self) -> Option<RootBinding> {
        match self {
            Self::Literal(_) => None,
            Self::Binding(binding) => Some(binding),
        }
    }

    /// The element count when it is a literal, `None` for a binding.
    pub(super) fn literal(self) -> Option<i128> {
        match self {
            Self::Literal(count) => Some(count),
            Self::Binding(_) => None,
        }
    }

    /// `true` when `range` visits exactly the indices `0..count`. A literal
    /// count accepts `0..N` and `0..=N-1`; a binding accepts only `0..n`, since
    /// `n - 1` is not a bare read.
    pub(super) fn is_covered_by(self, range: &HirRangeBinary) -> bool {
        if range.lo.as_int_literal() != Some(0) {
            return false;
        }
        match self {
            Self::Literal(count) => {
                let last_bound = match range.inclusive {
                    true => count.checked_sub(1),
                    false => Some(count),
                };
                last_bound.is_some_and(|bound| range.hi.as_int_literal() == Some(bound))
            }
            Self::Binding(binding) => {
                !range.inclusive && RootBinding::named_by(&range.hi) == Some(binding)
            }
        }
    }

    /// `true` when `limit` is the bound of a `while (i < limit)` loop that runs
    /// exactly `count` times from a zeroed counter.
    pub(super) fn is_limit(self, limit: &HirExpr) -> bool {
        match self {
            Self::Literal(count) => limit.as_int_literal() == Some(count),
            Self::Binding(binding) => RootBinding::named_by(limit) == Some(binding),
        }
    }
}

/// A freshly declared buffer whose fill loop is being looked for: the local and
/// its element count, which the loop's range is matched against.
#[derive(Clone, Copy)]
pub(super) struct FillTarget {
    pub(super) local: LocalId,
    pub(super) count: FillCount,
}

impl FillTarget {
    /// The buffer `stmt` declares with a zeroing a fill loop could replace, or
    /// `None` for any other statement.
    pub(super) fn declared_by(stmt: &HirStmt) -> Option<FillTarget> {
        Self::of_zero_repeat(stmt).or_else(|| Self::of_new_array(stmt))
    }

    /// `let buffer : T = T[N](0)`: a zero-byte fill over a literal count.
    fn of_zero_repeat(stmt: &HirStmt) -> Option<FillTarget> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return None;
        };
        let HirExprKind::ArrayRepeat {
            value,
            count,
            fill_elision,
            strategy: _,
            fill_byte: _,
            headered: _,
            count_proof: _,
            data_init: _,
        } = &decl.init.as_ref()?.kind
        else {
            return None;
        };
        // A null fill is a buffer of pointers: a store into a slot nobody wrote
        // would release a garbage occupant.
        let zero_scalar_fill =
            value.is_all_zero_bits() && !matches!(value.kind, HirExprKind::NullLiteral);
        // Already flipped on a previous run — idempotent.
        if fill_elision.is_elided() || !zero_scalar_fill {
            return None;
        }
        let count_value = count.as_int_literal().filter(|n| *n >= 0)?;
        // Only flip a buffer that, once the fill is dropped, still routes to a
        // heap tier `drop_insertion` frees: a stack-alloca buffer registered no
        // scope-exit free, so flipping it would `malloc` a buffer nobody frees.
        if !array_repeat_freed_when_uninit(value, count) {
            return None;
        }
        Some(FillTarget {
            local: decl.local,
            count: FillCount::Literal(count_value),
        })
    }

    /// `let buffer = new T[count]` over a plain scalar, for a literal or a
    /// bare-binding count read through the casts that keep its value. An owning
    /// element is left alone: storing into a slot that was never written would
    /// release a garbage previous occupant.
    fn of_new_array(stmt: &HirStmt) -> Option<FillTarget> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return None;
        };
        let HirExprKind::NewArray(allocation) = &decl.init.as_ref()?.kind else {
            return None;
        };
        // Already uninitialised: idempotent. A superseded buffer carries old contents.
        let already_unzeroed = allocation.data_init == DataInit::Unzeroed;
        if already_unzeroed || allocation.supersedes.is_some() || !allocation.may_start_unzeroed() {
            return None;
        }
        let count = match allocation.count.as_int_literal() {
            Some(n) if n >= 0 => FillCount::Literal(n),
            Some(_) => return None,
            // `new T[n as i64]` counts what `n` does: a widening keeps the value
            // the fill loop's bound `0..n` is matched against. A narrowing does not.
            None => {
                let counted = allocation.count.peel_widening_int_casts();
                FillCount::Binding(RootBinding::named_by(counted)?)
            }
        };
        Some(FillTarget {
            local: decl.local,
            count,
        })
    }
}
