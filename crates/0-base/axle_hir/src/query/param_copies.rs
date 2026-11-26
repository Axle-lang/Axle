//! The locals a body declares as a reassignable copy of a parameter:
//! `var left = n;`.
//!
//! Source code never re-binds a parameter, so a body that evolves one copies
//! it into a `var` first. Such a copy starts on the caller's value and may take
//! values of its own at later stores, which is exactly the shape of the entry
//! binding the release ledger synthesises for a parameter a pass writes. The
//! ledger reads this list to treat the author's copy the same way.
//!
//! Entry: any block. Exit: one [`ParamCopy`] per `var` declaration, at any
//! depth, whose initialiser is a bare read of a parameter, in walk order.

use axle_common::Mutability;

use crate::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use crate::{HirBlock, HirExprKind, HirStmt, HirStmtKind, LocalId, ParamId};

/// One `var <local> = <param>;` declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamCopy {
    /// The `var` the declaration introduces.
    pub local: LocalId,
    /// The parameter whose value it starts with.
    pub param: ParamId,
}

impl HirBlock {
    /// Every `var` this block declares, nested blocks included, from a bare
    /// read of a parameter.
    pub fn param_copies(&self) -> Vec<ParamCopy> {
        let mut collector = Collector { copies: Vec::new() };
        walk_hir_block(&mut collector, self);
        collector.copies
    }

}

struct Collector {
    copies: Vec<ParamCopy>,
}

impl HirVisit for Collector {
    // Only a bare parameter read starts a copy; every other initialiser is
    // the same "not one", which the wildcard says once.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let initial_param = decl.init.as_ref().and_then(|init| match init.kind {
                HirExprKind::Param(param) => Some(param),
                _ => None,
            });
            if let (Mutability::Mutable, Some(param)) = (&decl.mutability, initial_param) {
                self.copies.push(ParamCopy {
                    local: decl.local,
                    param,
                });
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{HirExpr, HirNodeId, HirType, HirVariableDecl};

    const COPY: u32 = 3;
    const PARAM: u32 = 1;

    fn decl(mutability: Mutability, init: HirExprKind) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(COPY),
                name: "n".into(),
                ty: HirType::I32,
                init: Some(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    init,
                )),
                mutability,
            }),
            Span::dummy(),
        )
    }

    fn block_of(stmt: HirStmt) -> HirBlock {
        HirBlock {
            stmts: vec![stmt],
            ..HirBlock::default()
        }
    }

    #[test]
    fn test_param_copies_var_from_a_parameter_is_listed() {
        let block = block_of(decl(
            Mutability::Mutable,
            HirExprKind::Param(ParamId::new(PARAM)),
        ));
        assert_eq!(
            block.param_copies(),
            vec![ParamCopy {
                local: LocalId::new(COPY),
                param: ParamId::new(PARAM),
            }]
        );
    }

    #[test]
    fn test_param_copies_let_from_a_parameter_is_not_listed() {
        let block = block_of(decl(
            Mutability::Immutable,
            HirExprKind::Param(ParamId::new(PARAM)),
        ));
        assert!(block.param_copies().is_empty());
    }

    #[test]
    fn test_param_copies_var_from_a_local_is_not_listed() {
        let block = block_of(decl(
            Mutability::Mutable,
            HirExprKind::Local(LocalId::new(PARAM)),
        ));
        assert!(block.param_copies().is_empty());
    }
}
