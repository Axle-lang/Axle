//! The block an array literal lowers to, and the value such a block yields.
//!
//! A literal whose elements are pointers is not one node: lowering binds the
//! buffer, fills it slot by slot, and yields a binding of it.
//!
//! Entry: a value-position `Block`. Exit: the initialiser its tail resolves to
//! through the block's own bindings, and whether the block does nothing but
//! allocate and fill — the two questions a reader asks before treating the
//! block's value as storage obtained right there.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, HirExprKind, HirLValue};
use crate::stmt::{HirStmt, HirStmtKind};

impl HirStmt {
    /// Whether this statement of a literal's block only names one of `bound`, names the
    /// buffer it allocates, or fills a slot of one.
    fn binds_or_fills(&self, bound: &HashSet<LocalId>) -> bool {
        let HirStmtKind::VariableDecl(decl) = &self.kind else {
            return self
                .filled_buffer()
                .is_some_and(|buffer| buffer.is_one_of(bound));
        };
        decl.init
            .as_ref()
            .is_some_and(|init| init.is_one_of(bound) || init.allocation_shape().is_some())
    }

    /// The buffer `buffer[i] = value;` stores into, when nobody reads the store's own
    /// value.
    fn filled_buffer(&self) -> Option<&HirExpr> {
        let HirStmtKind::Expression(store) = &self.kind else {
            return None;
        };
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &assign.target else {
            return None;
        };
        Some(receiver)
    }
}

impl HirExpr {
    fn is_one_of(&self, bound: &HashSet<LocalId>) -> bool {
        matches!(self.kind, HirExprKind::Local(id) if bound.contains(&id))
    }

    /// `true` when `self` is the block an array literal of pointers lowers to:
    /// bindings over a buffer it allocates, statement-position stores into that
    /// buffer's slots, and a tail yielding one of those bindings.
    ///
    /// The bindings owe no release of their own, so whoever takes the block's
    /// value is the buffer's only holder. Any other statement could hand the
    /// buffer to a second one — `{ let t = new T[n]; keep.buf = t; t }` — so a
    /// block holding one answers `false`.
    pub fn fills_a_buffer_it_allocated(&self) -> bool {
        let HirExprKind::Block(block) = &self.kind else {
            return false;
        };
        let bound: HashSet<LocalId> = block
            .stmts
            .iter()
            .filter_map(|stmt| {
                let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                    return None;
                };
                Some(decl.local)
            })
            .collect();
        block.stmts.iter().all(|stmt| stmt.binds_or_fills(&bound))
            && self
                .block_tail_binding_init()
                .is_some_and(|origin| origin.peel_transparent().allocation_shape().is_some())
    }

    /// The initialiser a value-position block's tail resolves to, following the
    /// block's **own** bindings.
    ///
    /// A block yields a name, and that name may be one hop from the value or
    /// several: an array literal binds the buffer, fills it, rebinds it and
    /// yields the rebinding. Each hop is a `let` the block itself declared, so
    /// each is a name whose value this block produced — following them is the
    /// same question asked one level in, not a claim on anything outside.
    ///
    /// The walk stops at the first initialiser that is not one of those hops,
    /// and that expression is the answer. A block nested in this one is an answer
    /// too: its tail is a name of its own, asked by the same question one level in.
    /// Any other name the block did **not** declare ends it with `None`: this
    /// body's provenance for such a name is whatever its own declaration stated,
    /// and reading it here would claim storage through a tail that merely mentions
    /// it.
    ///
    /// Bounded by the statement count, so a cycle — which sema does not build,
    /// and which nothing here should hang on — terminates instead of spinning.
    pub fn block_tail_binding_init(&self) -> Option<&HirExpr> {
        let HirExprKind::Block(block) = &self.kind else {
            return None;
        };
        let decl_init = |id: &LocalId| {
            block.stmts.iter().find_map(|stmt| {
                if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                    if decl.local == *id {
                        return decl.init.as_ref();
                    }
                }
                None
            })
        };
        let tail = block.result.as_deref()?.peel_transparent();
        let HirExprKind::Local(tail_binding) = &tail.kind else {
            return None;
        };
        let mut cursor = decl_init(tail_binding)?;
        for _ in 0..block.stmts.len() {
            let leaf = cursor.peel_transparent();
            let HirExprKind::Local(id) = &leaf.kind else {
                return Some(cursor);
            };
            let Some(bound_to) = decl_init(id) else {
                return cursor.nested_block();
            };
            cursor = bound_to;
        }
        None
    }

    /// The local a store of `self` gives a second name to, when it is one.
    ///
    /// The block of an array literal ends in a name too, but in one of its own: it
    /// names the buffer the block made and is gone once the block has yielded it. A
    /// store of the literal is the buffer's first holder, not its second.
    pub fn stored_local(&self) -> Option<LocalId> {
        match self.peel_casts().fills_a_buffer_it_allocated() {
            true => None,
            false => self.peel_to_local(),
        }
    }

    /// The block `self` is, under the casts around it.
    fn nested_block(&self) -> Option<&HirExpr> {
        let value = self.peel_casts();
        matches!(value.kind, HirExprKind::Block(_)).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    const BUFFER: LocalId = LocalId::new(1);
    const OUTER: LocalId = LocalId::new(9);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn read(local: LocalId) -> HirExpr {
        expr(HirExprKind::Local(local))
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn bind(init: HirExpr) -> HirStmt {
        stmt(HirStmtKind::VariableDecl(HirVariableDecl {
            local: BUFFER,
            name: "buffer".to_string(),
            ty: HirType::I32,
            init: Some(init),
            mutability: axle_common::Mutability::Immutable,
        }))
    }

    /// `{ let buffer = <init>; buffer }`, with `between` run before the tail.
    fn block_over(init: HirExpr, between: Vec<HirStmt>) -> HirExpr {
        let mut stmts = vec![bind(init)];
        stmts.extend(between);
        let block = HirBlock::with_result(stmts, read(BUFFER), Span::dummy());
        expr(HirExprKind::Block(Box::new(block)))
    }

    fn array() -> HirExpr {
        expr(HirExprKind::ArrayInit(Vec::new()))
    }

    #[test]
    fn test_stored_local_the_block_of_an_array_literal_is_nobodys_second_name() {
        let literal = block_over(array(), Vec::new());
        assert!(literal.fills_a_buffer_it_allocated());
        assert_eq!(literal.stored_local(), None);
    }

    #[test]
    fn test_stored_local_a_block_over_an_outer_name_keeps_its_name() {
        let renamed = block_over(read(OUTER), Vec::new());
        assert!(!renamed.fills_a_buffer_it_allocated());
        assert_eq!(renamed.stored_local(), Some(BUFFER));
        assert_eq!(read(OUTER).stored_local(), Some(OUTER));
        assert_eq!(array().stored_local(), None);
    }

    /// `{ let t = [..]; keep = t; t }`: the buffer has a second holder.
    #[test]
    fn test_a_block_that_hands_its_buffer_to_another_name_is_not_a_literal() {
        let kept = stmt(HirStmtKind::Expression(expr(HirExprKind::Assign(
            HirAssignExpr {
                target: HirLValue::Local(OUTER),
                value: Box::new(read(BUFFER)),
            },
        ))));
        let block = block_over(array(), vec![kept]);
        assert!(!block.fills_a_buffer_it_allocated());
        assert_eq!(block.stored_local(), Some(BUFFER));
    }
}
