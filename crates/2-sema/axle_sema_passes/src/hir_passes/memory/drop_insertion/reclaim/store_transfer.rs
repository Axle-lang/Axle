//! The stores that hand a block-local's value to another local for good.
//!
//! `buf = bigger;` as the last word on `bigger` is not an alias: nothing reads
//! `bigger` afterwards and nothing else holds its value, so the local the value
//! lands in is its sole owner from the store on. The flow analysis
//! ([`super::local_flow`]) reads this to call such a slot freshly defined; the
//! walker ([`super::store_generation`]) moves the release the same way.
//!
//! A store is the last word on its path in two positions: the last statement
//! of the block that declared `c` to mention it, and a store in an arm of an
//! `if` of that block when the arm then leaves the block by a jump
//! (`if (..) { buf = bigger; break; }`).
//!
//! Entry: one block, as sema left it. Exit: candidates only — whether the
//! source escapes anywhere else is the whole-function scan's answer, joined in
//! [`TransferCandidate::escapes_only_into_transfers`].

use std::collections::HashMap;

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmtKind};

/// An `x = c` store that is the last word on `c` on its path, where `c` was
/// declared earlier in the same block from an owning value.
#[derive(Clone, Debug)]
pub(super) struct TransferCandidate {
    /// The assignment expression.
    pub(super) store: HirNodeId,
    /// The block-local whose value moves.
    pub(super) source: LocalId,
    /// The operand of the store that reads `source`.
    value: HirNodeId,
}

impl TransferCandidate {
    /// The candidates among the direct statements and the result of `block`,
    /// and in the arms of its `if` statements that leave it by a jump.
    /// `owns_value` says whether an initialiser leaves its local the sole owner.
    pub(super) fn in_block(block: &HirBlock, owns_value: impl Fn(&HirExpr) -> bool) -> Vec<Self> {
        let declared: HashMap<LocalId, usize> = block
            .stmts
            .iter()
            .enumerate()
            .filter_map(|(at, stmt)| {
                let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                    return None;
                };
                let init = decl.init.as_ref()?;
                owns_value(init).then_some((decl.local, at))
            })
            .collect();
        let statement_stores = block.stmts.iter().enumerate().filter_map(|(at, stmt)| {
            let HirStmtKind::Expression(e) = &stmt.kind else {
                return None;
            };
            Some((at, e))
        });
        let tail_store = block.result.as_deref().map(|e| (block.stmts.len(), e));
        let mut found: Vec<Self> = statement_stores
            .chain(tail_store)
            .filter_map(|(at, e)| Self::of_store(block, &declared, at, e))
            .collect();
        for (at, stmt) in block.stmts.iter().enumerate() {
            if let HirStmtKind::If(branch) = &stmt.kind {
                found.extend(Self::in_leaving_arms(branch, &declared, at));
            }
        }
        found
    }

    fn of_store(
        block: &HirBlock,
        declared: &HashMap<LocalId, usize>,
        at: usize,
        store: &HirExpr,
    ) -> Option<Self> {
        let candidate = Self::of_shape(store)?;
        if *declared.get(&candidate.source)? >= at {
            return None;
        }
        let mentioned_after = block
            .stmts
            .iter()
            .skip(at + 1)
            .any(|s| s.locals_mentioned().contains(&candidate.source))
            || (at < block.stmts.len()
                && block
                    .result
                    .as_ref()
                    .is_some_and(|r| r.locals_mentioned().contains(&candidate.source)));
        (!mentioned_after).then_some(candidate)
    }

    /// `x = c` between two distinct locals, whatever block it sits in.
    fn of_shape(store: &HirExpr) -> Option<Self> {
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Local(target) = &assign.target else {
            return None;
        };
        let HirExprKind::Local(source) = &assign.value.kind else {
            return None;
        };
        (target != source).then_some(Self {
            store: store.id,
            source: *source,
            value: assign.value.id,
        })
    }

    /// The stores in the arms of `branch` (the statement at `at` of the block
    /// that declared `declared`) after which the arm mentions the source no more
    /// and leaves that block.
    ///
    /// The `if` is a statement of the declaring block, so no loop sits between
    /// the arm and that block: an arm that never falls through
    /// ([`HirBlock::leaves_join`]) leaves it, by a `break`, a `continue`, a
    /// `return` or a `throw`.
    fn in_leaving_arms(
        branch: &HirIfStmt,
        declared: &HashMap<LocalId, usize>,
        at: usize,
    ) -> Vec<Self> {
        let else_block = match &branch.else_arm {
            Some(HirElse::Block(block)) => Some(block),
            Some(HirElse::ElseIf(_)) | None => None,
        };
        std::iter::once(&branch.then_block)
            .chain(else_block)
            .filter(|arm| arm.result.is_none() && arm.leaves_join())
            .flat_map(|arm| {
                arm.stmts.iter().enumerate().filter_map(move |(i, stmt)| {
                    let HirStmtKind::Expression(e) = &stmt.kind else {
                        return None;
                    };
                    let candidate = Self::of_shape(e)?;
                    let declared_before = *declared.get(&candidate.source)? < at;
                    let mentioned_after = arm.stmts[i + 1..]
                        .iter()
                        .any(|s| s.locals_mentioned().contains(&candidate.source));
                    (declared_before && !mentioned_after).then_some(candidate)
                })
            })
            .collect()
    }

    /// `true` when every place `source` escapes is one of the transfer stores
    /// of `source`: nothing else in the function aliases, moves or returns its
    /// value, and each of those stores ends its path's use of it.
    pub(super) fn escapes_only_into_transfers(
        &self,
        sites: &HashMap<LocalId, Vec<HirNodeId>>,
        candidates: &[Self],
    ) -> bool {
        let is_transfer_operand = |site: &HirNodeId| {
            candidates
                .iter()
                .any(|c| c.source == self.source && c.value == *site)
        };
        sites
            .get(&self.source)
            .is_some_and(|at| at.iter().all(is_transfer_operand))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::{ArraySize, HirType};

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

    use super::TransferCandidate;

    /// The local the stores write.
    const TARGET: u32 = 0;
    /// The block-local whose value they move.
    const SOURCE: u32 = 1;
    /// The store inside the `if` arm.
    const ARM_STORE: u32 = 10;
    /// The store that follows the `if`.
    const BLOCK_STORE: u32 = 20;

    fn buffer() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I8),
        }
    }

    fn ex(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn declare_source() -> HirStmt {
        stmt(HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(SOURCE),
            name: "bigger".into(),
            ty: buffer(),
            init: Some(ex(2, buffer(), HirExprKind::ArrayInit(Vec::new()))),
            mutability: Default::default(),
        }))
    }

    fn store(id: u32) -> HirStmt {
        let value = ex(id + 1, buffer(), HirExprKind::Local(LocalId::new(SOURCE)));
        stmt(HirStmtKind::Expression(ex(
            id,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(TARGET)),
                value: Box::new(value),
            }),
        )))
    }

    fn when(arm: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::If(HirIfStmt {
            condition: ex(3, HirType::Bool, HirExprKind::BoolLiteral(true)),
            then_block: HirBlock::new(arm, Span::dummy()),
            else_arm: None,
        }))
    }

    fn stores_found(arm: Vec<HirStmt>) -> Vec<HirNodeId> {
        let block = HirBlock::new(
            vec![declare_source(), when(arm), store(BLOCK_STORE)],
            Span::dummy(),
        );
        TransferCandidate::in_block(&block, |init| {
            matches!(init.kind, HirExprKind::ArrayInit(_))
        })
        .iter()
        .map(|candidate| candidate.store)
        .collect()
    }

    /// `if (..) { buf = bigger; break; } buf = bigger;` — the arm leaves the
    /// block after its store, so both stores are the last word on their path.
    #[test]
    fn test_store_in_an_arm_that_leaves_the_block_is_a_transfer() {
        let found = stores_found(vec![store(ARM_STORE), stmt(HirStmtKind::Break)]);
        assert!(found.contains(&HirNodeId::new(ARM_STORE)));
        assert!(found.contains(&HirNodeId::new(BLOCK_STORE)));
    }

    /// Control: an arm that falls through reaches the second store, which reads
    /// the source again, so its store hands nothing over.
    #[test]
    fn test_store_in_an_arm_that_falls_through_is_not_a_transfer() {
        let found = stores_found(vec![store(ARM_STORE)]);
        assert!(!found.contains(&HirNodeId::new(ARM_STORE)));
    }

    /// The source escapes through its two transfer stores and nowhere else;
    /// one more escape (a third name taking it) disqualifies them all.
    #[test]
    fn test_escapes_only_into_transfers_reads_every_escape_of_the_source() {
        let block = HirBlock::new(
            vec![
                declare_source(),
                when(vec![store(ARM_STORE), stmt(HirStmtKind::Break)]),
                store(BLOCK_STORE),
            ],
            Span::dummy(),
        );
        let found = TransferCandidate::in_block(&block, |_| true);
        let operands = vec![
            HirNodeId::new(ARM_STORE + 1),
            HirNodeId::new(BLOCK_STORE + 1),
        ];
        let mut sites = HashMap::from([(LocalId::new(SOURCE), operands)]);
        assert!(found
            .iter()
            .all(|c| c.escapes_only_into_transfers(&sites, &found)));
        if let Some(at) = sites.get_mut(&LocalId::new(SOURCE)) {
            at.push(HirNodeId::new(99));
        }
        assert!(!found
            .iter()
            .any(|c| c.escapes_only_into_transfers(&sites, &found)));
    }
}
