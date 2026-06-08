//! Intra-block common-subexpression elimination (CSE).
//!
//! Pipeline role: a `run_post_check` transform that, within a single
//! block, computes a repeated pure-arithmetic subexpression **once** into
//! a temporary and reuses it — `let total = (r*3) + (r*3)` becomes
//! `let _cse = r*3; let total = _cse + _cse`.
//!
//! Sound-by-restriction. A subexpression is a CSE candidate only when:
//! - it is a **non-trivial pure-arithmetic tree** (`Unary` / `ArithBinary`
//!   / `BitBinary` / `CmpBinary` over locals / params / `this` /
//!   literals) — it reads no memory and calls nothing, and
//! - it contains no `Div` / `Mod` — so materialising it once, before the
//!   first use, can never move a divide-by-zero trap, and
//! - **every operand it reads is never written anywhere in the block**
//!   (no reassignment, compound-assign, `++`/`--`, or address-of).
//!
//! Under those rules every textual occurrence in the block evaluates to
//! the same value, and the single temporary — inserted just before the
//! statement of the first occurrence — holds exactly that value. Float
//! subexpressions are fine: CSE reuses the identical computation, so the
//! bit-pattern is unchanged (unlike a reflexive `x==x` fold).
//!
//! Scope. Candidates are gathered only from a statement's top-level value
//! expression (a `let` initialiser, an assignment / compound RHS, an
//! expression statement, a `return` value) and only by descending through
//! pure-arithmetic nodes — never into a nested block, `if`, ternary,
//! match, or short-circuit operand, which carry their own control flow
//! (nested blocks are CSE'd independently as the visitor recurses
//! bottom-up). A temporary that ends up single-use after rewriting is
//! removed by the following `dce` pass.
//!
//! ## `HirNodeId` duplication contract
//! The temporary's initialiser is a clone of the first occurrence, so its
//! parser-assigned `HirNodeId`s appear twice. This is safe for every
//! current consumer: a candidate is pure arithmetic, so no duplicated node
//! is ever a `Call` (the only node kind keyed by id — `tail_call_sites`),
//! mirroring the `auto_vectorize` contract.

use std::collections::{HashMap, HashSet};

use axle_ast::Mutability;
use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr, walk_hir_stmt, HirVisit, HirVisitMut};
use axle_hir::{
    ArithOp, BitOp, CmpOp, HirBlock, HirExpr, HirExprKind, HirLValue, HirLocal, HirProgram,
    HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, NodeIdAllocator, ParamId, UnaryOp,
};

/// Structural fingerprint of a CSE-eligible subexpression. Excludes node
/// id and span (two source occurrences differ there but must compare
/// equal); floats are keyed by bit pattern so `+0.0` / `-0.0` / `NaN`
/// never wrongly merge.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Local(u32),
    Param(u32),
    This,
    Int(i64),
    Bool(bool),
    Char(char),
    FloatBits(u64),
    Arith(ArithOp, Box<Key>, Box<Key>),
    Bit(BitOp, Box<Key>, Box<Key>),
    Cmp(CmpOp, Box<Key>, Box<Key>),
    Unary(UnaryOp, Box<Key>),
}

/// Locals / params a block writes — a value reading any of these is not
/// stable across the block, so it is never CSE'd.
#[derive(Default)]
struct BlockWrites {
    locals: HashSet<LocalId>,
    params: HashSet<ParamId>,
}

/// Eliminate repeated pure-arithmetic subexpressions per block.
pub(super) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        let mut cse = Cse {
            ids: &mut ids,
            locals: &mut f.locals,
        };
        cse.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

struct Cse<'a> {
    ids: &'a mut NodeIdAllocator,
    locals: &'a mut Vec<HirLocal>,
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
        let writes = collect_writes(block);
        let mut counts: HashMap<Key, usize> = HashMap::new();
        for stmt in &block.stmts {
            for e in stmt_values(stmt) {
                count_keys(e, &writes, &mut counts);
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
        for mut stmt in std::mem::take(&mut block.stmts) {
            for e in stmt_values(&stmt) {
                self.emit_decls(e, &repeated, &writes, &mut emitted, &mut out);
            }
            for top in stmt_top_exprs_mut(&mut stmt) {
                self.replace_in_value(top, &writes, &emitted);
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
    ) {
        if is_operator_root(e) {
            if let Some(key) = build_key(e, writes) {
                if repeated.contains(&key) && !emitted.contains_key(&key) {
                    let tmp = self.fresh_local(&e.ty, e.span);
                    out.push(self.make_decl(tmp, e.clone()));
                    emitted.insert(key, tmp);
                }
            }
        }
        if let Some(children) = e.trivial_leaf_children() {
            for c in children {
                self.emit_decls(c, repeated, writes, emitted, out);
            }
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
    ) {
        match &mut e.kind {
            HirExprKind::Assign(a) => self.replace_in_value(&mut a.value, writes, emitted),
            HirExprKind::Compound(c) => self.replace_in_value(&mut c.value, writes, emitted),
            _ => self.replace_keys(e, writes, emitted),
        }
    }

    /// Replace each occurrence of an emitted key with a read of its
    /// temporary (top-down: a matched node is not descended into).
    fn replace_keys(
        &mut self,
        e: &mut HirExpr,
        writes: &BlockWrites,
        emitted: &HashMap<Key, LocalId>,
    ) {
        if is_operator_root(e) {
            if let Some(key) = build_key(e, writes) {
                if let Some(&tmp) = emitted.get(&key) {
                    let (span, ty) = (e.span, e.ty.clone());
                    *e = HirExpr::new(self.ids.fresh(), span, ty, HirExprKind::Local(tmp));
                    return;
                }
            }
        }
        if let Some(children) = e.trivial_leaf_children_mut() {
            for c in children {
                self.replace_keys(c, writes, emitted);
            }
        }
    }

    /// Register a fresh `Alloca`-backed temporary; id is one past the
    /// current max (`locals` is neither sorted nor gap-free), saturating
    /// at the `u32` ceiling.
    fn fresh_local(&mut self, ty: &HirType, span: axle_diagnostics::Span) -> LocalId {
        let next = self
            .locals
            .iter()
            .map(|l| l.id.0)
            .max()
            .map_or(0, |m| m.saturating_add(1));
        let id = LocalId::new(next);
        self.locals.push(HirLocal {
            id,
            name: "_cse".to_string(),
            ty: ty.clone(),
            span,
            ..HirLocal::default()
        });
        id
    }

    fn make_decl(&mut self, local: LocalId, init: HirExpr) -> HirStmt {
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
}

/// The top-level value expression(s) a statement owns unconditionally —
/// the only places CSE candidates are gathered. Conservative: statements
/// not listed contribute none (no loop variants, so no manual-walk
/// concern).
fn stmt_values(stmt: &HirStmt) -> Vec<&HirExpr> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(vd) => vd.init.iter().collect(),
        HirStmtKind::Return(Some(e)) => vec![e],
        HirStmtKind::Expression(e) => vec![value_of(e)],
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
        _ => Vec::new(),
    }
}

/// The right-hand value of an assignment / compound-assignment, else the
/// expression itself — the part that holds a CSE-able computation.
fn value_of(e: &HirExpr) -> &HirExpr {
    match &e.kind {
        HirExprKind::Assign(a) => &a.value,
        HirExprKind::Compound(c) => &c.value,
        _ => e,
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

fn count_keys(e: &HirExpr, writes: &BlockWrites, counts: &mut HashMap<Key, usize>) {
    if is_operator_root(e) {
        if let Some(key) = build_key(e, writes) {
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    if let Some(children) = e.trivial_leaf_children() {
        for c in children {
            count_keys(c, writes, counts);
        }
    }
}

/// Structural key of `e`, or `None` if any part is non-pure-arithmetic,
/// contains `Div` / `Mod`, or reads a local / param the block writes.
fn build_key(e: &HirExpr, writes: &BlockWrites) -> Option<Key> {
    match &e.kind {
        HirExprKind::Local(l) => (!writes.locals.contains(l)).then_some(Key::Local(l.0)),
        HirExprKind::Param(p) => (!writes.params.contains(p)).then_some(Key::Param(p.0)),
        HirExprKind::This => Some(Key::This),
        HirExprKind::IntLiteral(v) => Some(Key::Int(*v)),
        HirExprKind::BoolLiteral(b) => Some(Key::Bool(*b)),
        HirExprKind::CharLiteral(c) => Some(Key::Char(*c)),
        HirExprKind::FloatLiteral(f) => Some(Key::FloatBits(f.to_bits())),
        HirExprKind::Unary(u) => Some(Key::Unary(u.op, Box::new(build_key(&u.operand, writes)?))),
        HirExprKind::ArithBinary(ab) if !matches!(ab.op, ArithOp::Div | ArithOp::Mod) => Some(
            Key::Arith(ab.op, key_box(&ab.lhs, writes)?, key_box(&ab.rhs, writes)?),
        ),
        HirExprKind::BitBinary(bb) => Some(Key::Bit(
            bb.op,
            key_box(&bb.lhs, writes)?,
            key_box(&bb.rhs, writes)?,
        )),
        HirExprKind::CmpBinary(cb) => Some(Key::Cmp(
            cb.op,
            key_box(&cb.lhs, writes)?,
            key_box(&cb.rhs, writes)?,
        )),
        // Div / Mod, memory reads, calls, allocations, control flow,
        // string concat, casts — not CSE-able here.
        _ => None,
    }
}

fn key_box(e: &HirExpr, writes: &BlockWrites) -> Option<Box<Key>> {
    build_key(e, writes).map(Box::new)
}

/// Collect every local / param the block reassigns or address-takes
/// (transitively, including nested blocks).
fn collect_writes(block: &HirBlock) -> BlockWrites {
    let mut c = WriteCollector {
        writes: BlockWrites::default(),
    };
    c.visit_block(block);
    c.writes
}

struct WriteCollector {
    writes: BlockWrites,
}

impl HirVisit for WriteCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(target) = expr.lvalue_write_target() {
            match target {
                HirLValue::Local(l) => {
                    self.writes.locals.insert(*l);
                }
                HirLValue::Param(p) => {
                    self.writes.params.insert(*p);
                }
                HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => {}
            }
        }
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Local(l) = inner.kind {
                self.writes.locals.insert(l);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirProgram};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Mul,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
            }),
        )
    }

    fn add(a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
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

    fn run_block(stmts: Vec<HirStmt>, mut locals: Vec<HirLocal>) -> Vec<HirStmt> {
        let mut ids = NodeIdAllocator::new(1000);
        let mut block = HirBlock::new(stmts, Span::new(0, 1));
        let mut cse = Cse {
            ids: &mut ids,
            locals: &mut locals,
        };
        cse.visit_block(&mut block);
        block.stmts
    }

    #[test]
    fn test_repeated_subexpr_hoisted_once() {
        // let total = (r0*3) + (r0*3);  →  let _cse = r0*3; let total = _cse + _cse;
        let three = || {
            HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::I32,
                HirExprKind::IntLiteral(3),
            )
        };
        let init = add(mul(local(0), three()), mul(local(0), three()));
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(out.len(), 2, "one temp decl + the let, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        // The `total` init is now `_cse + _cse` — both sides bare locals.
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
        let assign = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(local(1)),
            }),
        );
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                HirStmt::new(HirStmtKind::Expression(assign), Span::new(0, 1)),
                let_stmt(6, mul(local(0), local(1))),
            ],
            Vec::new(),
        );
        // No temp inserted (3 statements unchanged in count).
        assert_eq!(out.len(), 3);
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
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

    #[test]
    fn test_empty_program_is_noop() {
        let mut p = HirProgram::new();
        run(&mut p);
        assert!(p.functions.is_empty());
    }
}
