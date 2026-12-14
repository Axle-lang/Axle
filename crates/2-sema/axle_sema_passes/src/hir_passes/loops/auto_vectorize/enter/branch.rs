//! `if` statements in a loop body: a conditional store and a running extremum.
//!
//! Entry: an `if` of the body. Exit: a store of a select — every arm of a chain
//! that ends in `else` writes the same element, so the chain is one store of
//! `cond ? a : b` — or a reduction, when a bare `if` assigns an accumulator the
//! comparison picks. Any other `if` is unsupported: a chain with no final `else`
//! stores on some iterations only, and storing the old value back for the others
//! would touch an element the scalar loop never read.

use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmtKind};

use axle_sema_kernel::vectorize::{Access, Expr, Stmt, Unsupported};

use super::describer::Describer;
use super::fold::Fold;

/// One arm's store: where it writes and what.
struct ArmStore<'h> {
    receiver: &'h HirExpr,
    idx: &'h HirExpr,
    check: BoundsCheckPolicy,
    len_source: HirLenSource,
    value: &'h HirExpr,
}

impl<'h> ArmStore<'h> {
    /// The arm when its block is exactly `buffer[idx] = value`.
    fn of_block(block: &'h HirBlock) -> Option<Self> {
        let assignment = block.single_assign()?;
        let HirLValue::Index {
            receiver,
            idx,
            check,
            len_source,
            ..
        } = &assignment.target
        else {
            return None;
        };

        Some(Self {
            receiver,
            idx,
            check: check.value,
            len_source: *len_source,
            value: &assignment.value,
        })
    }

    fn same_destination(&self, other: &Self) -> bool {
        self.receiver.same_pure_value(other.receiver) && self.idx.same_pure_value(other.idx)
    }
}

/// `if (c0) { d[i] = v0 } else if (c1) { d[i] = v1 } else { d[i] = v2 }`: each
/// test with its arm, in order, then the arm taken when every test fails.
struct Chain<'h> {
    tests: Vec<(&'h HirExpr, ArmStore<'h>)>,
    otherwise: ArmStore<'h>,
}

impl<'h> Chain<'h> {
    /// The chain when every arm is a store and the last arm is a plain `else`.
    fn of(branch: &'h HirIfStmt) -> Option<Self> {
        let mut tests = Vec::new();
        let mut current = branch;
        loop {
            tests.push((&current.condition, ArmStore::of_block(&current.then_block)?));

            match &current.else_arm {
                Some(HirElse::Block(block)) => {
                    return Some(Self {
                        tests,
                        otherwise: ArmStore::of_block(block)?,
                    });
                }
                Some(HirElse::ElseIf(next)) => {
                    let HirStmtKind::If(inner) = &next.kind else {
                        return None;
                    };
                    current = inner;
                }
                None => return None,
            }
        }
    }

    fn arms(&self) -> impl Iterator<Item = &ArmStore<'h>> {
        self.tests
            .iter()
            .map(|(_, arm)| arm)
            .chain(std::iter::once(&self.otherwise))
    }
}

impl Describer<'_> {
    /// Describe an `if` of the body.
    pub(super) fn branch(&mut self, branch: &HirIfStmt) -> Stmt {
        match branch.has_else() {
            true => self.conditional_store(branch),
            false => self.conditional_extremum(branch),
        }
    }

    /// A chain of stores to one element as a single store of a select.
    fn conditional_store(&mut self, branch: &HirIfStmt) -> Stmt {
        let Some(chain) = Chain::of(branch) else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let first = &chain.otherwise;
        let Some(lane) = Self::store_lane(first.receiver) else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        if !chain.arms().all(|arm| arm.same_destination(first)) {
            return Stmt::Unsupported(Unsupported::Statement);
        }

        let Some(access) = self.chain_access(&chain) else {
            return Stmt::Unsupported(Unsupported::Index);
        };

        let mut value = self.expr(first.value);
        if self.lane_of(value) != lane {
            return Stmt::Unsupported(Unsupported::ElementType);
        }

        for (test, arm) in chain.tests.iter().rev() {
            let taken = self.expr(arm.value);
            let condition = self.condition(test);
            if self.lane_of(taken) != lane {
                return Stmt::Unsupported(Unsupported::ElementType);
            }
            value = self.push(
                Expr::Select {
                    condition,
                    taken,
                    otherwise: value,
                },
                lane,
            );
        }
        Stmt::Store { access, value }
    }

    /// The one access every arm shares. Its guard is owed when any arm's was:
    /// each iteration runs exactly one arm, so the arms together touch every
    /// element the span covers.
    fn chain_access(&mut self, chain: &Chain<'_>) -> Option<Access> {
        let mut shared: Option<Access> = None;
        for arm in chain.arms() {
            let access = self.access(arm.receiver, arm.idx, arm.check, arm.len_source)?;
            shared = Some(match shared {
                None => access,
                Some(mut kept) => {
                    kept.guard = kept.guard.joined(access.guard);
                    kept
                }
            });
        }
        shared
    }

    /// `if (x > acc) { acc = x; }` as a running extremum.
    fn conditional_extremum(&mut self, branch: &HirIfStmt) -> Stmt {
        let HirExprKind::CmpBinary(comparison) = &branch.condition.kind else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let Some(assignment) = branch.then_block.single_assign() else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let HirLValue::Local(local) = &assignment.target else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        match Fold::of_guarded_assignment(*local, comparison, &assignment.value) {
            Some(fold) => self.reduce(*local, &assignment.value.ty, fold.op, fold.operand),
            None => Stmt::Unsupported(Unsupported::Statement),
        }
    }
}
