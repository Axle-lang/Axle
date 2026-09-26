//! Intra-block common-subexpression elimination (CSE).
//!
//! Pipeline role: a `run_post_check` transform that, within a single
//! block, computes a repeated pure-arithmetic subexpression **once** into
//! a temporary and reuses it — `let total = (r*3) + (r*3)` becomes
//! `let _cse = r*3; let total = _cse + _cse`.
//!
//! Sound-by-restriction. A subexpression is a CSE candidate only when:
//! - it is a **non-trivial pure-arithmetic tree** (`Unary` / `ArithBinary`
//!   / `BitBinary` / `CmpBinary` over locals / params / `self` /
//!   literals) — it reads no memory and calls nothing, and
//! - it contains no `Div` / `Mod` — so materialising it once, before the
//!   first use, can never move a divide-by-zero trap, and
//! - **every operand it reads is stable at that position** — the
//!   position-sensitive write window ([`writes::WriteWindow`], F2): a
//!   candidate is only merged among occurrences that all precede the first
//!   write to any of its operands, so the reuse window is write-free.
//!
//! ## What is scanned (F1 + F5)
//!
//! Candidates are gathered from a statement's top-level value expression
//! (a `let` initialiser, an assignment / compound RHS, an expression
//! statement, a `return` value) **and** from the condition of an `if` /
//! `while` (F5 — a guard's arithmetic dominates the reuses after it; F2
//! disqualifies it when the loop writes its operands). The descent reaches
//! the arithmetic nested under a **read-only carrier** — `Index.idx`,
//! `Call.args`, `Cast.expr`, `Field.receiver` (F1) — gated by
//! [`axle_hir::HirExpr::is_read_only_expr`] so no candidate is ever hoisted
//! across a side effect. It never enters a nested block, `if` body,
//! ternary, match, or short-circuit operand, which carry their own control
//! flow (nested blocks are CSE'd independently as the visitor recurses
//! bottom-up). A temporary that ends up single-use after rewriting is
//! removed by the following `dce` pass.
//!
//! This F1 descent is **local to CSE**: the shared
//! `axle_hir::HirExpr::trivial_leaf_children` predicate (read by LICM too)
//! is left untouched — [`cse_children`] layers the read-only-carrier
//! positions on top of it here.
//!
//! ## `HirNodeId` duplication contract
//! The temporary's initialiser is a clone of the first occurrence, so its
//! parser-assigned `HirNodeId`s appear twice. This is safe for every
//! current consumer: a candidate is pure arithmetic, so no duplicated node
//! is ever a `Call` (the only node kind keyed by id — `tail_call_sites`),
//! mirroring the `auto_vectorize` contract. The F7 key memo ([`key`])
//! deliberately does **not** key on `HirNodeId` — the zero placeholder is
//! shared by many structurally-distinct nodes — but on node identity
//! (address), cleared whenever a statement moves, so a hit is always the
//! identical node and equal keys always mean equal structure.

mod key;
mod writes;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_ast::Mutability;
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::NodeBuilder;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId, MutationRef, NodeIdAllocator,
};

use axle_hir_facts::place::addr_taken::{self, AddressTaken};

use key::{build_key, Key, KeyCache};
use writes::{BlockWrites, WriteWindow};

/// Eliminate repeated pure-arithmetic subexpressions per block.
pub(super) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Whole-function aliasing floor: a binding whose address escapes a
        // block can be mutated in place by a `*p = …` store the block's write
        // window cannot attribute to it (`axle_hir_facts::place::addr_taken` module docs). Computed
        // before the walk borrows the body mutably.
        let addr_taken = addr_taken::collect(&f.body);
        let mut cse = Cse {
            ids: &mut ids,
            minter: super::LocalMinter::for_function(f),
            addr_taken,
        };
        cse.visit_block(&mut f.body);
        cse.minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

struct Cse<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Detached minter for `_cse` temporaries — appended onto the function's
    /// `locals` after the walk (`fresh_local` never re-reads the live table).
    minter: super::LocalMinter,
    /// Bindings whose address is taken anywhere in the function. A statement
    /// that writes memory poisons every one of them at its position, so a
    /// candidate reading one is never merged across a store that an escaped
    /// pointer could route to it (see [`axle_hir_facts::place::addr_taken`]).
    addr_taken: AddressTaken,
}

impl axle_hir::NodeBuilder for Cse<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Cse<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        // Bottom-up: CSE nested blocks (own statement runs / control-flow
        // children) before this block's own run, via the central walker.
        walk_hir_block_mut(self, block);
        self.cse_run(block);
    }
}

impl Cse<'_> {
    /// CSE this block's own statement list (not its nested blocks).
    fn cse_run(&mut self, block: &mut HirBlock) {
        let window = WriteWindow::build(block, &self.addr_taken);
        let mut cache: KeyCache = HashMap::new();
        let mut counts: HashMap<Key, usize> = HashMap::new();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let writes = window.visible_at(i);
            for e in stmt_values(stmt) {
                count_keys(e, &writes, &mut counts, &mut cache);
            }
        }
        let repeated: HashSet<Key> = counts
            .into_iter()
            .filter(|(_, c)| *c >= 2)
            .map(|(k, _)| k)
            .collect();
        if repeated.is_empty() {
            return;
        }
        let mut emitted: HashMap<Key, LocalId> = HashMap::new();
        let mut out = Vec::with_capacity(block.stmts.len());
        for (i, mut stmt) in mem::take(&mut block.stmts).into_iter().enumerate() {
            // `into_iter` moves each statement to a *reused* stack slot, so
            // node addresses from the count pass (and prior iterations) are
            // stale/recycled: drop them so a hit only ever resolves to a
            // node live in THIS iteration (emit + replace share it).
            cache.clear();
            let writes = window.visible_at(i);
            for e in stmt_values(&stmt) {
                self.emit_decls(e, &repeated, &writes, &mut emitted, &mut out, &mut cache);
            }
            for top in stmt_top_exprs_mut(&mut stmt) {
                self.replace_in_value(top, &writes, &emitted, &mut cache);
            }
            out.push(stmt);
        }
        block.stmts = out;
    }

    /// For each repeated key first seen in `e`, materialise `let _cse =
    /// <subtree>` into `out` and record the temporary.
    fn emit_decls(
        &mut self,
        e: &HirExpr,
        repeated: &HashSet<Key>,
        writes: &BlockWrites,
        emitted: &mut HashMap<Key, LocalId>,
        out: &mut Vec<HirStmt>,
        cache: &mut KeyCache,
    ) {
        if is_operator_root(e) {
            if let Some(key) = build_key(e, writes, cache) {
                if repeated.contains(&key) && !emitted.contains_key(&key) {
                    let tmp = self.fresh_local(&e.ty, e.span);
                    out.push(make_decl(tmp, e.clone()));
                    emitted.insert(key, tmp);
                }
            }
        }
        for c in cse_children(e) {
            self.emit_decls(c, repeated, writes, emitted, out, cache);
        }
    }

    /// Descend through an assignment / compound-assignment wrapper to the
    /// value it computes, then run the key replacement there. Recursion
    /// (a call) rather than a returned `&mut` sidesteps the borrow-checker
    /// limitation on threading `e` out of a `match &mut e.kind`.
    fn replace_in_value(
        &mut self,
        e: &mut HirExpr,
        writes: &BlockWrites,
        emitted: &HashMap<Key, LocalId>,
        cache: &mut KeyCache,
    ) {
        match &mut e.kind {
            HirExprKind::Assign(a) => self.replace_in_value(&mut a.value, writes, emitted, cache),
            HirExprKind::Compound(c) => self.replace_in_value(&mut c.value, writes, emitted, cache),
            _ => self.replace_keys(e, writes, emitted, cache),
        }
    }

    /// Replace each occurrence of an emitted key with a read of its
    /// temporary (top-down: a matched node is not descended into).
    fn replace_keys(
        &mut self,
        e: &mut HirExpr,
        writes: &BlockWrites,
        emitted: &HashMap<Key, LocalId>,
        cache: &mut KeyCache,
    ) {
        if is_operator_root(e) {
            if let Some(key) = build_key(e, writes, cache) {
                if let Some(&tmp) = emitted.get(&key) {
                    let (span, ty) = (e.span, e.ty.clone());
                    *e = self.build_expr(span, ty, HirExprKind::Local(tmp));
                    return;
                }
            }
        }
        for c in cse_children_mut(e) {
            self.replace_keys(c, writes, emitted, cache);
        }
    }

    /// Register a fresh `Alloca`-backed temporary (see
    /// [`crate::hir_passes::LocalMinter`]).
    fn fresh_local(&mut self, ty: &HirType, span: axle_diagnostics::Span) -> LocalId {
        self.minter.fresh(|_| "_cse".to_string(), ty.clone(), span)
    }
}

/// The sub-expressions CSE descends into: the pure-arith operands
/// (`trivial_leaf_children`) or, for a read-only carrier, its arithmetic-
/// bearing positions (F1). The two are disjoint — a carrier is never a
/// trivial-leaf parent — so no node is descended twice.
fn cse_children(e: &HirExpr) -> Vec<&HirExpr> {
    match e.trivial_leaf_children() {
        Some(children) => children,
        None => read_only_carrier_children(e),
    }
}

/// `&mut` mirror of [`cse_children`]. The kind is decided immutably first
/// so the two `&mut` accessors never overlap-borrow `e`.
fn cse_children_mut(e: &mut HirExpr) -> Vec<&mut HirExpr> {
    if e.trivial_leaf_children().is_some() {
        e.trivial_leaf_children_mut().unwrap_or_default()
    } else {
        read_only_carrier_children_mut(e)
    }
}

/// The read-only sub-expressions of a carrier CSE may descend into (F1):
/// an `Index`'s index, a `Call`'s arguments, a `Cast`'s operand, a field
/// access's receiver. Each is included only when it is itself read-only,
/// so a candidate hoisted out of it is never lifted across a side effect.
fn read_only_carrier_children(e: &HirExpr) -> Vec<&HirExpr> {
    let mut out = Vec::new();
    match &e.kind {
        HirExprKind::Index(ix) if ix.idx.is_read_only_expr() => out.push(ix.idx.as_ref()),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) if f.receiver.is_read_only_expr() => {
            out.push(f.receiver.as_ref())
        }
        HirExprKind::Cast(c) if c.expr.is_read_only_expr() => out.push(c.expr.as_ref()),
        HirExprKind::Call(c) => {
            for a in &c.args {
                if a.is_read_only_expr() {
                    out.push(a);
                }
            }
        }
        _ => {}
    }
    out
}

/// `&mut` mirror of [`read_only_carrier_children`].
fn read_only_carrier_children_mut(e: &mut HirExpr) -> Vec<&mut HirExpr> {
    let mut out = Vec::new();
    match &mut e.kind {
        HirExprKind::Index(ix) if ix.idx.is_read_only_expr() => {
            out.push(ix.idx.as_mut());
        }
        HirExprKind::Field(f) | HirExprKind::SafeField(f) if f.receiver.is_read_only_expr() => {
            out.push(f.receiver.as_mut());
        }
        HirExprKind::Cast(c) if c.expr.is_read_only_expr() => {
            out.push(c.expr.as_mut());
        }
        HirExprKind::Call(c) => {
            for a in &mut c.args {
                if a.is_read_only_expr() {
                    out.push(a);
                }
            }
        }
        _ => {}
    }
    out
}

/// Build `let _cse = <init>;` binding the materialised subexpression to a
/// fresh temporary (stateless — the temporary id is minted by the caller).
fn make_decl(local: LocalId, init: HirExpr) -> HirStmt {
    let span = init.span;
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "_cse".to_string(),
            ty: init.ty.clone(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

/// The top-level value expression(s) a statement owns unconditionally —
/// the places CSE candidates are gathered: a bound / returned / evaluated
/// value, plus an `if` / `while` guard (F5). Conservative: statements not
/// listed contribute none. Only one loop variant (`While`) is named, well
/// under the manual-full-walk threshold.
fn stmt_values(stmt: &HirStmt) -> Vec<&HirExpr> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(vd) => vd.init.iter().collect(),
        HirStmtKind::Return(Some(e)) => vec![e],
        HirStmtKind::Expression(e) => vec![value_of(e)],
        HirStmtKind::If(f) => vec![&f.condition],
        HirStmtKind::While(w) => vec![&w.condition],
        _ => Vec::new(),
    }
}

/// A statement's top-level expression(s) for the mutable rewrite pass —
/// the raw expression, *not* unwrapped (the `Assign`/`Compound` wrapper is
/// descended by [`Cse::replace_in_value`]). Returning an owned `Vec` (not
/// a borrow of the statement) keeps the wildcard arm borrow-clean.
fn stmt_top_exprs_mut(stmt: &mut HirStmt) -> Vec<&mut HirExpr> {
    match &mut stmt.kind {
        HirStmtKind::VariableDecl(vd) => vd.init.iter_mut().collect(),
        HirStmtKind::Return(Some(e)) => vec![e],
        HirStmtKind::Expression(e) => vec![e],
        HirStmtKind::If(f) => vec![&mut f.condition],
        HirStmtKind::While(w) => vec![&mut w.condition],
        _ => Vec::new(),
    }
}

/// The right-hand value of an assignment / compound-assignment, else the
/// expression itself — the part that holds a CSE-able computation.
fn value_of(e: &HirExpr) -> &HirExpr {
    // Unwrap a store's RHS, else pass the expression through. Matched on
    // the mutation family — no generic-kind enumeration, no wildcard.
    match e.as_mutation() {
        Some(MutationRef::Assign(a)) => &a.value,
        Some(MutationRef::Compound(c)) => &c.value,
        Some(MutationRef::IncDec(_)) | None => e,
    }
}

/// `true` when `e`'s root is an arithmetic operator — the only shapes
/// worth a temporary (a bare leaf is free to recompute).
fn is_operator_root(e: &HirExpr) -> bool {
    matches!(
        e.kind,
        HirExprKind::Unary(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::CmpBinary(_)
    )
}

fn count_keys(
    e: &HirExpr,
    writes: &BlockWrites,
    counts: &mut HashMap<Key, usize>,
    cache: &mut KeyCache,
) {
    if is_operator_root(e) {
        if let Some(key) = build_key(e, writes, cache) {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    for c in cse_children(e) {
        count_keys(c, writes, counts, cache);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, ArraySize, BoundsCheckPolicy, CmpOp, HirArithBinary, HirCmpBinary,
        HirIfStmt, HirIndexExpr, HirLValue, HirLenSource, HirLocal, HirNodeId, IndexSignedness,
        ScalarSignedness,
    };

    use super::*;
    use crate::hir_passes;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
        arith(ArithOp::Mul, a, b)
    }

    fn add(a: HirExpr, b: HirExpr) -> HirExpr {
        arith(ArithOp::Add, a, b)
    }

    fn sub(a: HirExpr, b: HirExpr) -> HirExpr {
        arith(ArithOp::Sub, a, b)
    }

    fn arith(op: ArithOp, a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    fn arr_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn index(recv: HirExpr, idx: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn let_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    fn assign_stmt(target: u32, value: HirExpr) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(target)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    fn float_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::F64,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn float_add(a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::F64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::F64,
                exactness: Default::default(),
            }),
        )
    }

    fn float_let_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("f{id}"),
                ty: HirType::F64,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    /// The number of `_cse` temporaries the pass hoisted out of `stmts`.
    fn hoisted_temps(stmts: &[HirStmt]) -> usize {
        stmts
            .iter()
            .filter(|s| matches!(&s.kind, HirStmtKind::VariableDecl(vd) if vd.name == "_cse"))
            .count()
    }

    fn run_block(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> Vec<HirStmt> {
        run_block_with_addr(stmts, locals, Default::default())
    }

    /// [`run_block`] with a caller-supplied whole-function address-taken set —
    /// the B6 aliasing-floor tests need a binding marked address-taken in an
    /// enclosing scope the scanned block never shows.
    fn run_block_with_addr(
        stmts: Vec<HirStmt>,
        mut locals: Vec<HirLocal>,
        addr_taken: AddressTaken,
    ) -> Vec<HirStmt> {
        let mut ids = NodeIdAllocator::new(1000);
        let mut block = HirBlock::new(stmts, Span::new(0, 1));
        let mut cse = Cse {
            ids: &mut ids,
            minter: crate::hir_passes::LocalMinter::from_seed(hir_passes::next_local_id(&locals)),
            addr_taken,
        };
        cse.visit_block(&mut block);
        cse.minter.append_to(&mut locals);
        let _ = locals;
        block.stmts
    }

    /// `a*b` and `b*a` are the same value, so the second reuses the first's
    /// temporary instead of computing a second one.
    #[test]
    fn test_commuted_operands_share_one_temp() {
        let init = add(mul(local(0), local(1)), mul(local(1), local(0)));
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 1, "one temp for both spellings");
    }

    /// Subtraction does not commute: `a - b` and `b - a` stay distinct.
    #[test]
    fn test_commuted_subtraction_is_not_merged() {
        let init = add(sub(local(0), local(1)), sub(local(1), local(0)));
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "`a - b` is not `b - a`");
    }

    /// Associativity is never normalised: `(a+b)+c` and `a+(b+c)`.
    #[test]
    fn test_reassociated_operands_are_not_merged() {
        let lhs = add(add(local(0), local(1)), local(2));
        let rhs = add(local(0), add(local(1), local(2)));
        let out = run_block(vec![let_stmt(5, add(lhs, rhs))], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "associativity is not commuted");
    }

    /// Float `Add` opts out of the canonical order (NaN payload).
    #[test]
    fn test_commuted_float_operands_are_not_merged() {
        let init = float_add(
            float_add(float_local(0), float_local(1)),
            float_add(float_local(1), float_local(0)),
        );
        let out = run_block(vec![float_let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "float add keeps its operand order");
    }

    #[test]
    fn test_repeated_subexpr_hoisted_once() {
        // let total = (r0*3) + (r0*3);  →  let _cse = r0*3; let total = _cse + _cse;
        let init = add(mul(local(0), int(3)), mul(local(0), int(3)));
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(out.len(), 2, "one temp decl + the let, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::VariableDecl(vd) = &out[1].kind else {
            panic!("expected let");
        };
        let HirExprKind::ArithBinary(ab) = &vd.init.as_ref().unwrap().kind else {
            panic!("expected add");
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::Local(_)));
        assert!(matches!(ab.rhs.kind, HirExprKind::Local(_)));
    }

    #[test]
    fn test_single_use_not_hoisted() {
        let out = run_block(vec![let_stmt(5, mul(local(0), local(1)))], Vec::new());
        assert_eq!(out.len(), 1, "no temp for a single use");
    }

    #[test]
    fn test_reassigned_operand_blocks_cse() {
        // r0 is reassigned between the two uses → not stable → no CSE.
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                assign_stmt(0, local(1)),
                let_stmt(6, mul(local(0), local(1))),
            ],
            Vec::new(),
        );
        assert_eq!(out.len(), 3);
        assert_eq!(hoisted_temps(&out), 0, "no reuse across the write");
    }

    #[test]
    fn test_cross_statement_repeat_hoisted() {
        // let a = r0*r1; let b = r0*r1;  →  _cse hoisted before `a`.
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                let_stmt(6, mul(local(0), local(1))),
            ],
            Vec::new(),
        );
        assert_eq!(out.len(), 3, "temp + two lets, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    }

    // ── F1: arithmetic nested under a read-only carrier ──────────────

    /// `let a = arr[r0*3]; let b = arr[r0*3];` — the index `r0*3` repeats
    /// under an `Index` carrier and must be deduped (F1 descent).
    #[test]
    fn test_cse_dedups_a_common_index_expression() {
        let out = run_block(
            vec![
                let_stmt(5, index(arr_local(9), mul(local(0), int(3)))),
                let_stmt(6, index(arr_local(9), mul(local(0), int(3)))),
            ],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 1, "the common index `r0*3` is CSE'd");
        // Both index positions now read the temporary.
        for s in &out[1..] {
            let HirStmtKind::VariableDecl(vd) = &s.kind else {
                panic!("expected let");
            };
            let HirExprKind::Index(ix) = &vd.init.as_ref().unwrap().kind else {
                panic!("expected index");
            };
            assert!(
                matches!(ix.idx.kind, HirExprKind::Local(_)),
                "idx is now _cse"
            );
        }
    }

    // ── F7: memo keyed by node identity, not HirNodeId ───────────────

    /// Every node these helpers build carries the sentinel `HirNodeId(0)`,
    /// so a memo keyed on the id would collapse structurally-distinct nodes.
    /// The identity-keyed memo must instead dedup only genuinely-repeated
    /// structure: two identical index expressions merge to one temporary.
    #[test]
    fn test_cse_memo_dedups_repeated_structure_despite_shared_ids() {
        // `arr[r0*3] + arr[r0*3]` — every node id is 0, yet only the true
        // repeat (`r0*3`) is deduped, exactly once.
        let init = add(
            index(arr_local(9), mul(local(0), int(3))),
            index(arr_local(9), mul(local(0), int(3))),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 1, "repeated index `r0*3` deduped once");
    }

    // ── F5: `if` / `while` conditions are scanned ────────────────────

    /// `let a = r0*3; if (r0*3 < 10) {}` — the guard's `r0*3` is scanned
    /// (F5) and shares the temporary with the prior `let`.
    #[test]
    fn test_cse_scans_an_if_condition() {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op: CmpOp::Less,
                lhs: Box::new(mul(local(0), int(3))),
                rhs: Box::new(int(10)),
                unified_ty: HirType::I32,
            }),
        );
        let if_stmt = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(Vec::new(), Span::new(0, 1)),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        let out = run_block(
            vec![let_stmt(5, mul(local(0), int(3))), if_stmt],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 1, "guard `r0*3` CSE'd with the let");
    }

    // ── F2: position-sensitive availability ──────────────────────────

    /// Two occurrences that both precede the first write to their operand
    /// share a temporary — the write only happens *after* both uses, so
    /// the reuse window is write-free (the F2 refinement over whole-block).
    #[test]
    fn test_cse_reuses_a_repeat_before_the_first_write() {
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                let_stmt(6, mul(local(0), local(1))),
                assign_stmt(0, int(0)),
            ],
            Vec::new(),
        );
        assert_eq!(
            hoisted_temps(&out),
            1,
            "both uses precede the write to r0 → CSE'd"
        );
    }

    /// A write between the two occurrences splits the window: the later
    /// occurrence forms no key at its position, so nothing is hoisted.
    #[test]
    fn test_cse_not_reused_across_a_write() {
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                assign_stmt(0, int(0)),
                let_stmt(6, mul(local(0), local(1))),
            ],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 0, "the write breaks the reuse window");
    }

    // ── B6: store through an escaped `&x` breaks the reuse window ─────

    /// A store `*p = 0` as a standalone statement — the memory-write trigger
    /// the aliasing-floor tests place between two occurrences.
    fn deref_store_stmt(ptr_local: u32, value: HirExpr) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(ptr_local))),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    /// `let a = x*3; *p = 0; let b = x*3;` with `x` (local 0) address-taken in
    /// an enclosing scope. The `*p = 0` store may route to `x` through the
    /// escaped pointer, so `record_binding_write` ignoring the deref store is
    /// not enough — the address-taken poison marks `x` written at the store,
    /// so `b`'s `x*3` forms no key and is NOT merged with `a`'s stale value.
    #[test]
    fn test_cse_not_reused_across_a_store_to_an_address_taken_operand() {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        let out = run_block_with_addr(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                deref_store_stmt(9, int(0)),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
            addr,
        );
        assert_eq!(
            hoisted_temps(&out),
            0,
            "store through an escaped &x breaks the reuse window"
        );
    }

    /// Control: `x` is not address-taken, so `*p = 0` cannot alias it — both
    /// products are stable and still merge. The aliasing floor bites only
    /// when a binding truly escaped.
    #[test]
    fn test_cse_reused_across_store_when_operand_not_address_taken() {
        let out = run_block_with_addr(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                deref_store_stmt(9, int(0)),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
            Default::default(),
        );
        assert_eq!(
            hoisted_temps(&out),
            1,
            "no aliasing risk → the repeated product still merges"
        );
    }

    // ── width tag: different-width literal trees never merge ─────────

    fn int_ty(ty: HirType, n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            ty,
            HirExprKind::IntLiteral(n),
        )
    }

    fn mul_ty(ty: HirType, a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            ty.clone(),
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Mul,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: ty,
                exactness: Default::default(),
            }),
        )
    }

    fn let_stmt_ty(id: u32, ty: HirType, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    /// `let a : i64 = 100000*100000; let b : i32 = 100000*100000;` — the two
    /// products are structurally identical but compute different values at
    /// different widths, so they must NOT merge. Before the width tag they
    /// shared one key and `b` read an `i64` temporary as `i32`.
    #[test]
    fn test_cse_does_not_merge_literal_products_of_different_widths() {
        let a = let_stmt_ty(
            5,
            HirType::I64,
            mul_ty(
                HirType::I64,
                int_ty(HirType::I64, 100000),
                int_ty(HirType::I64, 100000),
            ),
        );
        let b = let_stmt_ty(
            6,
            HirType::I32,
            mul_ty(
                HirType::I32,
                int_ty(HirType::I32, 100000),
                int_ty(HirType::I32, 100000),
            ),
        );
        let out = run_block(vec![a, b], Vec::new());
        assert_eq!(
            hoisted_temps(&out),
            0,
            "different-width literal products must not merge"
        );
    }

    /// Control: identical-width literal products still merge — the width tag
    /// only splits genuinely-different widths, it does not over-reject.
    #[test]
    fn test_cse_merges_same_width_literal_products() {
        let a = let_stmt_ty(
            5,
            HirType::I64,
            mul_ty(
                HirType::I64,
                int_ty(HirType::I64, 7),
                int_ty(HirType::I64, 7),
            ),
        );
        let b = let_stmt_ty(
            6,
            HirType::I64,
            mul_ty(
                HirType::I64,
                int_ty(HirType::I64, 7),
                int_ty(HirType::I64, 7),
            ),
        );
        let out = run_block(vec![a, b], Vec::new());
        assert_eq!(
            hoisted_temps(&out),
            1,
            "identical-width literal products still merge"
        );
    }

    #[test]
    fn test_empty_program_is_noop() {
        let mut p = HirProgram::new();
        run(&mut p);
        assert!(p.functions.is_empty());
    }
}
