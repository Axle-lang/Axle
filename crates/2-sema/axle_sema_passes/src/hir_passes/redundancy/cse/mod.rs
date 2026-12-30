//! Intra-block common-subexpression elimination.
//!
//! A `run_post_check` transform: within one basic block, a repeated
//! pure-arithmetic subexpression is computed once into a `_cse` temporary and
//! reused. Runs right after `licm`, before `dce`; off on the LSP path.
//!
//! # Sound by restriction
//!
//! A candidate is a pure-arithmetic expression — no `Div` / `Mod` or overflowing
//! `+ - *` that can trap under the plain-operator policy (a trap is not a
//! value), no memory read, no call — so evaluating it once
//! cannot lose an effect, and only an operator root (unary / arith / bit / cmp)
//! is worth a temporary. A division is a value once
//! `HirArithBinary::division_cannot_trap` answers true: a float, a literal
//! divisor other than `0` and `-1`, or a divisor the stamps prove `>= 1`.
//!
//! [`key`] is the structural fingerprint a candidate and its duplicates share,
//! memoised by node **identity** rather than `HirNodeId`; two nodes merge only
//! when their keys are equal, and a width tag keeps `i64` and `i32` literal
//! products apart, so a rewrite never fuses values that differ.
//!
//! Availability is a position, not the block. [`writes`] records the writes
//! visible at each statement, so a subexpression is reusable at a later one
//! only while every operand is still stable there.
//!
//! A binding whose address is taken anywhere in the function is poisoned at
//! every memory-write position — a store through the escaped pointer (`*p = …`)
//! could route to it, and the write window cannot attribute that store to the
//! binding.
//!
//! Candidates come from a statement's top-level value, from an `if` / `while`
//! condition, and by descent into a read-only carrier: the index of an
//! `Index`, a `Call`'s arguments, a `Cast`'s operand, a `Field`'s receiver, each
//! gated by `is_read_only_expr` so the descent never crosses a write.

mod key;
mod writes;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::build::{refresh_stmt_ids, NodeBuilder};
use axle_hir::expr::{HirExpr, HirExprKind, MutationRef};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use key::{Key, KeyCache, KeyScope};
use writes::WriteWindow;

/// Eliminate repeated pure-arithmetic subexpressions per block.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Whole-function aliasing floor: a binding whose address escapes a
        // block can be mutated in place by a `*p = …` store the block's write
        // window cannot attribute to it (`axle_sema_facts::place::addr_taken` module docs). Computed
        // before the walk borrows the body mutably.
        let addr_taken = addr_taken::collect(&f.body);
        let mut cse = Cse {
            ids: &mut ids,
            minter: crate::hir_passes::LocalMinter::for_function(f),
            addr_taken,
        };
        cse.visit_block(&mut f.body);
        cse.minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

/// Where the first occurrence of each repeated key is materialised: the keys
/// that repeat, the temporaries already minted for them, and the statements the
/// declarations are appended to.
struct Emission<'a> {
    repeated: &'a HashSet<Key>,
    emitted: &'a mut HashMap<Key, LocalId>,
    out: &'a mut Vec<HirStmt>,
}

struct Cse<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Detached minter for `_cse` temporaries — appended onto the function's
    /// `locals` after the walk (`fresh_local` never re-reads the live table).
    minter: crate::hir_passes::LocalMinter,
    /// Bindings whose address is taken anywhere in the function. A statement
    /// that writes memory poisons every one of them at its position, so a
    /// candidate reading one is never merged across a store that an escaped
    /// pointer could route to it (see [`axle_sema_facts::place::addr_taken`]).
    addr_taken: AddressTaken,
}

impl axle_hir::build::NodeBuilder for Cse<'_> {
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
                let mut scope = KeyScope {
                    writes: &writes,
                    cache: &mut cache,
                };
                count_keys(e, &mut scope, &mut counts);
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
            let mut scope = KeyScope {
                writes: &writes,
                cache: &mut cache,
            };
            let mut emission = Emission {
                repeated: &repeated,
                emitted: &mut emitted,
                out: &mut out,
            };
            for e in stmt_values(&stmt) {
                self.emit_decls(e, &mut scope, &mut emission);
            }
            for top in stmt_top_exprs_mut(&mut stmt) {
                self.replace_in_value(top, &mut scope, emission.emitted);
            }
            out.push(stmt);
        }
        block.stmts = out;
    }

    /// For each repeated key first seen in `e`, materialise `let _cse =
    /// <subtree>` into `out` and record the temporary.
    fn emit_decls(&mut self, e: &HirExpr, scope: &mut KeyScope<'_>, emission: &mut Emission<'_>) {
        if let Some(key) = scope.operator_key(e) {
            if emission.repeated.contains(&key) && !emission.emitted.contains_key(&key) {
                let tmp = self.fresh_local(&e.ty, e.span);
                // The init is a copy of a subtree that stays where it is until
                // the replacement, and a nested key copies part of it again:
                // each copy gets ids of its own.
                let mut decl = make_decl(tmp, e.clone());
                refresh_stmt_ids(&mut decl, self.ids);
                emission.out.push(decl);
                emission.emitted.insert(key, tmp);
            }
        }
        for c in cse_children(e) {
            self.emit_decls(c, scope, emission);
        }
    }

    /// Descend through an assignment / compound-assignment wrapper to the
    /// value it computes, then run the key replacement there. Recursion
    /// (a call) rather than a returned `&mut` sidesteps the borrow-checker
    /// limitation on threading `e` out of a `match &mut e.kind`.
    fn replace_in_value(
        &mut self,
        e: &mut HirExpr,
        scope: &mut KeyScope<'_>,
        emitted: &HashMap<Key, LocalId>,
    ) {
        match &mut e.kind {
            HirExprKind::Assign(a) => self.replace_in_value(&mut a.value, scope, emitted),
            HirExprKind::Compound(c) => self.replace_in_value(&mut c.value, scope, emitted),
            _ => self.replace_keys(e, scope, emitted),
        }
    }

    /// Replace each occurrence of an emitted key with a read of its
    /// temporary (top-down: a matched node is not descended into).
    fn replace_keys(
        &mut self,
        e: &mut HirExpr,
        scope: &mut KeyScope<'_>,
        emitted: &HashMap<Key, LocalId>,
    ) {
        if let Some(key) = scope.operator_key(e) {
            if let Some(&tmp) = emitted.get(&key) {
                let (span, ty) = (e.span, e.ty.clone());
                *e = self.build_expr(span, ty, HirExprKind::Local(tmp));
                return;
            }
        }
        for c in cse_children_mut(e) {
            self.replace_keys(c, scope, emitted);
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
/// bearing positions. The two are disjoint — a carrier is never a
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

/// The read-only sub-expressions of a carrier CSE may descend into:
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
/// value, plus an `if` / `while` guard. Conservative: statements not
/// listed contribute none.
fn stmt_values(stmt: &HirStmt) -> Vec<&HirExpr> {
    match &stmt.kind {
        HirStmtKind::VariableDecl(vd) => vd.init.iter().collect(),
        HirStmtKind::Return(Some(e)) => vec![e],
        HirStmtKind::Expression(e) => vec![computed_part(e)],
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
fn computed_part(e: &HirExpr) -> &HirExpr {
    // Unwrap a store's RHS, else pass the expression through. Matched on
    // the mutation family — no generic-kind enumeration, no wildcard.
    match e.as_mutation() {
        Some(MutationRef::Assign(a)) => &a.value,
        Some(MutationRef::Compound(c)) => &c.value,
        Some(MutationRef::IncDec(_)) | None => e,
    }
}

fn count_keys(e: &HirExpr, scope: &mut KeyScope<'_>, counts: &mut HashMap<Key, usize>) {
    if let Some(key) = scope.operator_key(e) {
        *counts.entry(key).or_insert(0) += 1;
    }
    for c in cse_children(e) {
        count_keys(c, scope, counts);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ops::{ArithOp, CmpOp};
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::tables::builtins;
    use axle_hir_core::ty::{ArraySize, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, DivGuard, HirLenSource, IndexSignedness,
    };

    use axle_hir::expr::{
        CallEffect, HirArithBinary, HirCallExpr, HirCallTarget, HirCmpBinary, HirIndexExpr,
        HirLValue,
    };
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::HirIfStmt;

    use super::*;
    use crate::hir_passes;
    use crate::tests::{analyze_code, count_stmts};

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
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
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
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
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
    /// the aliasing-floor tests need a binding marked address-taken in an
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
            minter: hir_passes::LocalMinter::from_seed(hir_passes::temp_local::next_local_id(
                &locals,
            )),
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

    // ── arithmetic nested under a read-only carrier ──────────────────

    /// `let a = arr[r0*3]; let b = arr[r0*3];` — the index `r0*3` repeats
    /// under an `Index` carrier and must be deduped.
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

    // ── memo keyed by node identity, not HirNodeId ───────────────────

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

    // ── `if` / `while` conditions are scanned ────────────────────────

    /// `let a = r0*3; if (r0*3 < 10) {}` — the guard's `r0*3` is scanned
    /// and shares the temporary with the prior `let`.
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

    // ── position-sensitive availability ──────────────────────────────

    /// Two occurrences that both precede the first write to their operand
    /// share a temporary — the write only happens *after* both uses, so
    /// the reuse window is write-free (a refinement over whole-block).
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

    // ── a store through an escaped `&x` breaks the reuse window ───────

    /// A store `*p = 0` as a standalone statement — the memory-write trigger
    /// the aliasing-floor tests place between two occurrences.
    fn deref_store_stmt(ptr_local: u32, value: HirExpr) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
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

    /// The bulk copy `array_idioms` leaves behind: a store through `dst` with no
    /// `Assign` for the expression walk to find.
    fn array_copy_stmt(dst: u32, src: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayCopy(axle_hir::stmt::HirArrayCopyStmt {
                dst: local(dst),
                src: local(src),
                elem_ty: HirType::I32,
                range: axle_hir::expr::HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int(0)),
                    hi: Box::new(int(4)),
                    signedness: Default::default(),
                },
                lower_mode: axle_hir_core::verdict::ArrayBulkMode::RuntimeIntrinsic,
                bounds: axle_hir_core::verdict::BulkBounds::Proven,
            }),
            Span::new(0, 1),
        )
    }

    /// `let a = x*3; dst[0..4] = src[0..4]; let b = x*3;` with `x` escaped: the
    /// copy may land on `x` through the escaped pointer, so the second product
    /// is not the first one's value.
    #[test]
    fn test_cse_not_reused_across_a_bulk_copy_to_an_address_taken_operand() {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        let out = run_block_with_addr(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                array_copy_stmt(9, 8),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
            addr,
        );
        assert_eq!(
            hoisted_temps(&out),
            0,
            "a bulk store breaks the reuse window"
        );
    }

    /// The same window closed by a release: freeing storage an escaped pointer
    /// reaches is a write.
    #[test]
    fn test_cse_not_reused_across_a_free_of_an_address_taken_operand() {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        let out = run_block_with_addr(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                HirStmt::new(HirStmtKind::Free(local(9)), Span::new(0, 1)),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
            addr,
        );
        assert_eq!(hoisted_temps(&out), 0, "a release breaks the reuse window");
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
    /// different widths, so they must NOT merge: sharing one key would let
    /// `b` read an `i64` temporary as `i32`.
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

    fn cmp_of(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
            }),
        )
    }

    /// A call to the `abs` builtin over `args`. The pass treats every call as
    /// a possible writer and as opaque to its keys, so the callee's identity
    /// is only a carrier for the arguments.
    fn call_of(args: Vec<HirExpr>) -> HirExpr {
        let id = builtins::id_for(fn_name::ABS).expect("the abs builtin is registered");
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args,
                callee_span: Span::new(0, 1),
                effect: CallEffect::default(),
            }),
        )
    }

    fn call_stmt(args: Vec<HirExpr>) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(call_of(args)), Span::new(0, 1))
    }

    /// A division traps on a zero divisor, so two occurrences are not one
    /// value to share: the first trap must not move to a point the program
    /// would not reach.
    #[test]
    fn test_cse_does_not_merge_repeated_division() {
        let init = add(
            arith(ArithOp::Div, local(0), local(1)),
            arith(ArithOp::Div, local(0), local(1)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "a division is never hoisted");
    }

    /// The remainder shares the trap, so it is excluded for the same reason.
    #[test]
    fn test_cse_does_not_merge_repeated_remainder() {
        let init = add(
            arith(ArithOp::Mod, local(0), local(1)),
            arith(ArithOp::Mod, local(0), local(1)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "a remainder is never hoisted");
    }

    /// A division whose divisor the stamps prove `>= 1`.
    fn proven_positive_division(op: ArithOp, a: HirExpr, b: HirExpr) -> HirExpr {
        let mut e = arith(op, a, b);
        if let HirExprKind::ArithBinary(ab) = &mut e.kind {
            ab.div_mut().set_guard(Stamped::new(
                DivGuard::ProvenPositiveDivisor,
                PassId::DivGuard,
                Reason::ProvenPositiveDivisorRange,
            ));
        }
        e
    }

    /// A division the stamps prove total cannot trap, so it is a value like any
    /// other and its repeats share one temporary. Reddens when `Div` is
    /// excluded by operator alone.
    #[test]
    fn test_cse_merges_repeated_division_by_a_proven_positive_divisor() {
        let init = add(
            proven_positive_division(ArithOp::Div, local(0), local(1)),
            proven_positive_division(ArithOp::Div, local(0), local(1)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 1, "the proven division is shared");
    }

    #[test]
    fn test_cse_merges_repeated_remainder_by_a_proven_positive_divisor() {
        let init = add(
            proven_positive_division(ArithOp::Mod, local(0), local(1)),
            proven_positive_division(ArithOp::Mod, local(0), local(1)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 1, "the proven remainder is shared");
    }

    /// One proven occurrence beside an unproven one: the unproven one can trap,
    /// so the pair is not a repeat of one value.
    #[test]
    fn test_cse_does_not_merge_a_proven_division_with_an_unproven_one() {
        let init = add(
            proven_positive_division(ArithOp::Div, local(0), local(1)),
            arith(ArithOp::Div, local(0), local(1)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "an unproven division stays put");
    }

    /// A literal divisor other than `0` and `-1` is total without any stamp.
    #[test]
    fn test_cse_merges_repeated_division_by_a_literal() {
        let init = add(
            arith(ArithOp::Div, local(0), int(3)),
            arith(ArithOp::Div, local(0), int(3)),
        );
        let out = run_block(vec![let_stmt(5, init)], Vec::new());
        assert_eq!(hoisted_temps(&out), 1, "`x / 3` is shared");
    }

    /// An array element is a memory read, not an arithmetic leaf: two reads of
    /// the same element are not proven to see the same value.
    #[test]
    fn test_cse_does_not_merge_repeated_memory_read() {
        let read = || mul(index(arr_local(9), int(0)), int(2));
        let out = run_block(vec![let_stmt(5, read()), let_stmt(6, read())], Vec::new());
        assert_eq!(hoisted_temps(&out), 0, "a memory read is not a key");
    }

    /// An ordered comparison is pure and repeats, so it shares one temporary.
    #[test]
    fn test_cse_merges_repeated_ordered_comparison() {
        let less = || cmp_of(CmpOp::Less, local(0), local(1));
        let out = run_block(
            vec![
                let_stmt_ty(5, HirType::Bool, less()),
                let_stmt_ty(6, HirType::Bool, less()),
            ],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 1, "`r0 < r1` is computed once");
    }

    /// `<` does not commute: `r1 < r0` is a different predicate on the same
    /// operands, so it must not reuse the temporary for `r0 < r1`.
    #[test]
    fn test_cse_does_not_merge_mirrored_ordered_comparison() {
        let out = run_block(
            vec![
                let_stmt_ty(5, HirType::Bool, cmp_of(CmpOp::Less, local(0), local(1))),
                let_stmt_ty(6, HirType::Bool, cmp_of(CmpOp::Less, local(1), local(0))),
            ],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 0, "`<` is positional");
    }

    /// Equality is symmetric, so the mirrored spelling reuses the temporary.
    #[test]
    fn test_cse_merges_mirrored_equality() {
        let out = run_block(
            vec![
                let_stmt_ty(5, HirType::Bool, cmp_of(CmpOp::Eq, local(0), local(1))),
                let_stmt_ty(6, HirType::Bool, cmp_of(CmpOp::Eq, local(1), local(0))),
            ],
            Vec::new(),
        );
        assert_eq!(hoisted_temps(&out), 1, "`==` commutes");
    }

    /// The product inside a call's argument is a pure read-only operand of the
    /// call, so it is shared with a later use outside the call.
    #[test]
    fn test_cse_descends_into_call_arguments_for_a_shared_product() {
        let out = run_block(
            vec![
                let_stmt(5, call_of(vec![mul(local(0), int(3))])),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
        );
        assert_eq!(
            hoisted_temps(&out),
            1,
            "the argument's product is computed once"
        );
    }

    /// A call may write through any pointer it was handed, so a binding whose
    /// address escaped is not stable across it.
    #[test]
    fn test_cse_call_between_repeats_breaks_reuse_of_an_address_taken_operand() {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        let out = run_block_with_addr(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                call_stmt(vec![local(0)]),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
            addr,
        );
        assert_eq!(
            hoisted_temps(&out),
            0,
            "the call may have stored through `&x`"
        );
    }

    /// Control for the test above: with no escaped address the same call
    /// cannot reach `x`, so the repeat is still shared.
    #[test]
    fn test_cse_call_between_repeats_keeps_reuse_of_an_unaliased_operand() {
        let out = run_block(
            vec![
                let_stmt(5, mul(local(0), int(3))),
                call_stmt(vec![local(0)]),
                let_stmt(6, mul(local(0), int(3))),
            ],
            Vec::new(),
        );
        assert_eq!(
            hoisted_temps(&out),
            1,
            "nothing can write `x` through the call"
        );
    }

    /// A second run over a block the pass already rewrote finds no repeat left:
    /// the temporary's reads are leaves, and its one definition is a single use.
    #[test]
    fn test_cse_second_run_hoists_nothing_more() {
        let first = run_block(
            vec![
                let_stmt(5, mul(local(0), local(1))),
                let_stmt(6, mul(local(0), local(1))),
            ],
            Vec::new(),
        );
        let first_temps = hoisted_temps(&first);
        let second = run_block(first, Vec::new());
        assert_eq!(first_temps, 1, "the first run shares the product");
        assert_eq!(
            hoisted_temps(&second),
            first_temps,
            "the second run adds no temporary"
        );
    }

    /// Front end: two statements sharing `a * b` get one temporary in the real
    /// function, not one per use.
    #[test]
    fn test_cse_front_end_shares_a_product_between_two_lets() {
        let src = "fn f(a : i32, b : i32) : i32 {
    let x : i32 = a * b + 1;
    let y : i32 = a * b + 2;
    return x + y;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_cse_temp),
            1,
            "`a * b` is computed once"
        );
    }

    /// Front end: the same shape over a division is left alone, because each
    /// division is its own trap.
    #[test]
    fn test_cse_front_end_leaves_repeated_division_alone() {
        let src = "fn f(a : i32, b : i32) : i32 {
    let x : i32 = a / b + 1;
    let y : i32 = a / b + 2;
    return x + y;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(
            count_stmts(&program, "f", is_cse_temp),
            0,
            "no division is shared"
        );
    }

    fn is_cse_temp(kind: &HirStmtKind) -> bool {
        matches!(kind, HirStmtKind::VariableDecl(vd) if vd.name == "_cse")
    }
}
