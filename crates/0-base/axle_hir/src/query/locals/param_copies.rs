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
//! depth, whose initialiser is a bare read of a parameter, in walk order; and,
//! per parameter, how many places read it, so a copy that is the parameter's
//! only reader can stand for it.

use std::collections::HashMap;

use axle_common::Mutability;
use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{CaptureSource, HirExpr, HirExprKind};
use crate::program::HirFunction;
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};
use crate::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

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

    /// How many places in this block read `param`: a bare read, or a capture by
    /// a closure or a `spawn`. A copy that is the only one stands for the
    /// parameter, since nothing else sees its value.
    pub fn param_reads(&self, param: ParamId) -> usize {
        let mut counter = ReadCounter { param, reads: 0 };
        walk_hir_block(&mut counter, self);
        counter.reads
    }
}

impl HirFunction {
    /// The parameters a `var` copy can stand for, each with its copy: copied
    /// at the top of a body whose frame holds the parameters (not a machine),
    /// the copy overwritten, and the copy the parameter's only reader, so no
    /// other name ever sees the value the caller passed. The receiver is never
    /// one.
    pub fn copies_standing_for_their_parameter(&self) -> HashMap<ParamId, LocalId> {
        if self.is_machine() {
            return HashMap::new();
        }
        let overwritten = self.body.binding_writes().locals;
        let declared_at_the_top = |local: LocalId| {
            self.body.stmts.iter().any(
                |stmt| matches!(&stmt.kind, HirStmtKind::VariableDecl(decl) if decl.local == local),
            )
        };
        self.body
            .param_copies()
            .into_iter()
            .filter(|copy| overwritten.contains(&copy.local))
            .filter(|copy| declared_at_the_top(copy.local))
            .filter(|copy| self.body.param_reads(copy.param) == 1)
            .filter(|copy| self.receiver_param() != Some(copy.param))
            .map(|copy| (copy.param, copy.local))
            .collect()
    }
}

struct ReadCounter {
    param: ParamId,
    reads: usize,
}

impl HirVisit for ReadCounter {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::Param(read) if read == self.param) {
            self.reads += 1;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if matches!(source, CaptureSource::Param(read) if *read == self.param) {
            self.reads += 1;
        }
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
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirExpr;
    use crate::stmt::HirVariableDecl;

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
    fn test_param_reads_counts_each_read_of_the_parameter() {
        let block = HirBlock {
            stmts: vec![
                decl(Mutability::Mutable, HirExprKind::Param(ParamId::new(PARAM))),
                decl(
                    Mutability::Immutable,
                    HirExprKind::Param(ParamId::new(PARAM)),
                ),
                decl(
                    Mutability::Immutable,
                    HirExprKind::Param(ParamId::new(COPY)),
                ),
            ],
            ..HirBlock::default()
        };
        assert_eq!(block.param_reads(ParamId::new(PARAM)), 2);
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
