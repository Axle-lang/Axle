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
use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

impl HirBlock {
    /// The initialiser of the binding the block yields, when the tail is the only
    /// thing that reads it: `{ let made = next(t); drop t; made }` yields
    /// `next(t)`, and the binding only holds it past the release.
    ///
    /// A binding another statement mentions may have a second holder, or a
    /// release of its own, so it answers `None`.
    pub fn value_only_its_tail_reads(&self) -> Option<&HirExpr> {
        let yielded = self.result.as_deref()?.reads_local_under_casts()?;
        let read_before = self.stmts.iter().any(|stmt| stmt.mentions_local(yielded));
        match read_before {
            true => None,
            false => self.initialiser_of(yielded),
        }
    }

    /// What the declaration of `local` standing in this block binds it to.
    fn initialiser_of(&self, local: LocalId) -> Option<&HirExpr> {
        self.stmts.iter().find_map(|stmt| {
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                return (decl.local == local)
                    .then_some(decl.init.as_ref())
                    .flatten();
            }
            None
        })
    }
}

/// `buffer[i] = value;`, a statement whose own value nobody reads.
struct SlotStore<'e> {
    buffer: &'e HirExpr,
    value: &'e HirExpr,
}

impl<'e> SlotStore<'e> {
    fn of(stmt: &'e HirStmt) -> Option<Self> {
        let HirStmtKind::Expression(store) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Index { receiver, .. } = &assign.target else {
            return None;
        };
        Some(SlotStore {
            buffer: receiver,
            value: &assign.value,
        })
    }
}

impl HirStmt {
    /// Whether this statement of a literal's block only names one of `bound`, names a value
    /// that reads none of them, or fills a slot of one.
    fn binds_or_fills(&self, bound: &HashSet<LocalId>) -> bool {
        let HirStmtKind::VariableDecl(decl) = &self.kind else {
            return SlotStore::of(self).is_some_and(|store| store.buffer.is_one_of(bound));
        };
        decl.init
            .as_ref()
            .is_some_and(|init| init.is_one_of(bound) || !init.reads_one_of(bound))
    }
}

impl HirExpr {
    fn is_one_of(&self, bound: &HashSet<LocalId>) -> bool {
        matches!(self.kind, HirExprKind::Local(id) if bound.contains(&id))
    }

    fn reads_one_of(&self, bound: &HashSet<LocalId>) -> bool {
        bound.iter().any(|local| self.contains_read_of(*local))
    }

    /// `true` when `self` is the block an array literal of pointers lowers to:
    /// bindings over a buffer it allocates, statement-position stores into that
    /// buffer's slots, and a tail yielding one of those bindings. A binding that
    /// reads none of them, such as the name given to a temporary an element is
    /// made from, is no holder of the buffer.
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

    /// The values written in the slots of the buffer `self` makes: the elements of an
    /// array literal, in either form it lowers to, and none for `new T[n]`. `None` when
    /// `self` makes no buffer, or fills it by copying another.
    pub fn elements_of_a_new_buffer(&self) -> Option<Vec<&HirExpr>> {
        if matches!(self.kind, HirExprKind::NewArray(_)) {
            return Some(Vec::new());
        }
        if let HirExprKind::HeapArrayInit { elements, .. } = &self.kind {
            return Some(elements.iter().collect());
        }
        let HirExprKind::Block(block) = &self.kind else {
            return None;
        };
        let starts_empty = self
            .block_tail_binding_init()
            .is_some_and(|origin| matches!(origin.kind, HirExprKind::NewArray(_)));
        if !starts_empty || !self.fills_a_buffer_it_allocated() {
            return None;
        }
        let stores = block.stmts.iter().filter_map(SlotStore::of);
        Some(stores.map(|store| store.value).collect())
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
        let tail = block.result.as_deref()?.peel_transparent();
        let HirExprKind::Local(tail_binding) = &tail.kind else {
            return None;
        };
        let mut cursor = block.initialiser_of(*tail_binding)?;
        for _ in 0..block.stmts.len() {
            let leaf = cursor.peel_transparent();
            let HirExprKind::Local(id) = &leaf.kind else {
                return Some(cursor);
            };
            let Some(bound_to) = block.initialiser_of(*id) else {
                return cursor.nested_block();
            };
            cursor = bound_to;
        }
        None
    }

    /// Whether this is the block an array literal lowers to. One that makes an object and
    /// gives it by its name, `{ let made = new T(); made }`, has the same shape and is not.
    pub fn is_an_array_literal_block(&self) -> bool {
        self.ty.peel_nullable().is_dynamic_array() && self.fills_a_buffer_it_allocated()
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
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        AccessBytes, FrameConfinement, HirAllocStrategy, HirLenSource, IndexSignedness,
    };

    use crate::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirNewArray};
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

    /// `{ let buffer = [..]; <between>; buffer }`.
    fn yielding(between: Vec<HirStmt>) -> HirBlock {
        let mut stmts = vec![bind(array())];
        stmts.extend(between);
        HirBlock::with_result(stmts, read(BUFFER), Span::dummy())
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

    #[test]
    fn test_value_only_its_tail_reads_is_the_initialiser_of_the_yielded_binding() {
        let outer_read = stmt(HirStmtKind::Expression(read(OUTER)));
        assert!(yielding(Vec::new()).value_only_its_tail_reads().is_some());
        let past_a_release = yielding(vec![outer_read]);
        assert!(past_a_release.value_only_its_tail_reads().is_some());
    }

    #[test]
    fn test_value_only_its_tail_reads_refuses_a_binding_another_statement_reads() {
        let read_again = stmt(HirStmtKind::Expression(read(BUFFER)));
        let read_twice = yielding(vec![read_again]);
        assert!(read_twice.value_only_its_tail_reads().is_none());
    }

    #[test]
    fn test_value_only_its_tail_reads_refuses_a_name_from_outside() {
        let block = HirBlock::with_result(vec![bind(array())], read(OUTER), Span::dummy());
        assert!(block.value_only_its_tail_reads().is_none());
        let unit = HirBlock::new(vec![bind(array())], Span::dummy());
        assert!(unit.value_only_its_tail_reads().is_none());
    }

    fn new_buffer() -> HirExpr {
        expr(HirExprKind::NewArray(HirNewArray {
            elem: HirType::I32,
            count: Box::new(expr(HirExprKind::IntLiteral(2))),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: FrameConfinement::default(),
        }))
    }

    fn put_in_a_slot(value: HirExpr) -> HirStmt {
        stmt(HirStmtKind::Expression(expr(HirExprKind::Assign(
            HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(read(BUFFER)),
                    idx: Box::new(expr(HirExprKind::IntLiteral(0))),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::default(),
                    len_source: HirLenSource::default(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            },
        ))))
    }

    #[test]
    fn test_elements_of_a_new_buffer_reads_both_forms_of_a_literal() {
        let one_node = expr(HirExprKind::HeapArrayInit {
            elements: vec![read(OUTER), read(OUTER)],
            strategy: HirAllocStrategy::default(),
        });
        let filled = block_over(new_buffer(), vec![put_in_a_slot(read(OUTER))]);
        let count = |made: &HirExpr| made.elements_of_a_new_buffer().map(|put| put.len());
        assert_eq!(count(&one_node), Some(2));
        assert_eq!(count(&filled), Some(1));
        assert_eq!(count(&new_buffer()), Some(0));
    }

    /// A buffer that comes from elsewhere holds values this expression does not name.
    #[test]
    fn test_elements_of_a_new_buffer_refuses_what_it_did_not_fill() {
        let renamed = block_over(read(OUTER), vec![put_in_a_slot(read(OUTER))]);
        let over_a_literal = block_over(array(), Vec::new());
        assert!(read(OUTER).elements_of_a_new_buffer().is_none());
        assert!(renamed.elements_of_a_new_buffer().is_none());
        assert!(over_a_literal.elements_of_a_new_buffer().is_none());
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

#[cfg(test)]
#[path = "literal_block_tests.rs"]
mod literal_block_tests;
