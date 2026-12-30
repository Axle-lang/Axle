//! Dominance-based bounds-check elision — stamp `BoundsCheckPolicy::Elided` on an
//! `arr[i]` access whose identical guard already ran on every path that reaches it.
//!
//! Where `range` proves *what the index is*, this proves *that the guard already
//! ran*, reasoning about no value at all — which is why it reaches indices no
//! interval can bound.
//!
//! A proof is a signature ([`sig::Sig`]) — the predicate codegen emits, in the
//! terms that decide it — reduced from the receiver and the index by
//! [`sig::note_index`]. The two guard shapes give two signatures: a `Const(n)`
//! guard is `icmp uge idx, n`, so the base pointer is not part of it and one
//! guard covers a row of same-capacity buffers, while a `Header` guard reads
//! the base's header, so the base place *is* part of it.
//!
//! A signature is recorded only for an access whose length `len_source` already
//! stamped — the pass reads that stamp, not a length. An access already
//! `Elided` records nothing: it emits no predicate, so seeding from it would
//! let an unchecked access disarm the guard of a plain `a[i]` below it.
//!
//! [`DomElision`] threads one dominator set of `(base, index)` signatures along a
//! **region** — a stretch that runs unconditionally, in a fixed order, once — and
//! clears it at every barrier: a loop, a call, a short-circuit, any construct whose
//! evaluation order the walk does not model.
//!
//! The set is an [`axle_sema_kernel::scope::ScopeStack`] (`V = ()`) used as a **branch
//! bracket**: a conditional pushes a frame per arm, so a proof established inside the
//! arm dies at the pop (the arm may not have run) while one established before the
//! branch sits outside and survives. Invalidation runs the other way — a write inside
//! an arm sweeps **every** frame — so the pop cannot resurrect a stale dominator.
//!
//! A statement threads the set only when it evaluates its expressions
//! unconditionally and exactly once: an `Expression`, a `VariableDecl` (whose
//! rebinding drops the proofs naming that local) and a nested `Block` continue
//! the region; an `If` threads its condition and brackets each arm; `Break` /
//! `Continue` change nothing. Every other statement — a loop, `return` /
//! `throw`, `try`, a compiler-inserted release — clears the set and re-enters
//! its children through `walk_hir_stmt_mut`.
//!
//! An expression threads along its unconditionally-evaluated spine: leaves, the
//! left-then-right operands of an eager binary, a single-child wrapper, a field
//! or deref receiver; everything else is a barrier re-entered through
//! `walk_hir_expr_mut`.
//!
//! The traversal descends children in the order codegen evaluates them (an `Assign` /
//! `Compound` resolves the target place — and its guard — before the value), and a
//! signature enters the set only *after* the access it names. That is an assumption
//! about another crate, so a codegen that swapped the order would leave the walk
//! eliding a guard for an access that now runs second — the trap it removed being the
//! one holding the store inside the buffer.
//! `assignment_resolves_its_target_before_its_value.axle` makes the order observable
//! in an exit code.
//!
//! A write that could move a tracked base or index clears the set — a binding rebind,
//! a store through a `Field` / `Deref` place, taking an address, or a call; an element
//! store does not, since base, index and length are unchanged.
//!
//! The pass only ever writes `Elided`, never `Checked`: an un-run pass, or any access
//! it cannot prove dominated, keeps the conservative guard. Codegen reads the stamp at
//! `mem/index/gep.rs` exactly as for the interval pass.

mod sig;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use crate::hir_analyses::bounds_dom::sig::{
    clear_all, drop_proofs_reading, note_index, target_invalidates, Domset,
};

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every dominated
/// duplicate index guard across the program's rewritable bodies.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_rewritable_functions_mut() {
        DomElision.visit_block(&mut f.body);
    }
}

/// The walk itself. It carries no per-function table: every fact it needs
/// about a length is already stamped on the access by `len_source`, which the
/// schedule runs first and unconditionally.
struct DomElision;

impl HirVisitMut for DomElision {
    /// A block reached through the canonical walker opens a fresh region:
    /// it is a loop body, a catch handler, or another subtree a barrier
    /// deliberately re-entered, and nothing carries into it. The owned
    /// [`DomElision::process_block`] threads the dominator set once inside.
    fn visit_block(&mut self, block: &mut HirBlock) {
        let mut seen = Domset::new();
        self.process_block(&mut seen, block);
    }

    /// Likewise for a statement the canonical walker hands back (a `for`
    /// initialiser, a `defer` body): its own region, seeded empty.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        let mut seen = Domset::new();
        self.process_stmt(&mut seen, stmt);
    }

    /// Likewise for an expression: a barrier re-enters each child through
    /// here, and each child is its own region — so an access under one
    /// child of a barrier never dominates a sibling.
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let mut seen = Domset::new();
        self.process_expr(&mut seen, expr);
    }
}

impl DomElision {
    /// Thread `seen` through `block`'s statements in order, then its tail
    /// expression. Statement *k* runs before statement *k+1* on every path
    /// that reaches *k+1*, so the set carries across the boundary.
    fn process_block(&mut self, seen: &mut Domset, block: &mut HirBlock) {
        for stmt in &mut block.stmts {
            self.process_stmt(seen, stmt);
        }
        if let Some(result) = &mut block.result {
            self.process_expr(seen, result);
        }
    }

    /// Walk one statement, keeping `seen` alive across it when the
    /// statement runs its expressions unconditionally and exactly once.
    /// Anything else is a barrier: it clears the set and re-enters its
    /// children through the canonical walker as fresh regions.
    fn process_stmt(&mut self, seen: &mut Domset, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            // Evaluated in full whenever the statement is reached.
            HirStmtKind::Expression(e) => {
                self.process_expr(seen, e);
                return;
            }

            // The initialiser runs in the region; the declaration then
            // rebinds `d.local`, so every proof reading it stops holding.
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &mut d.init {
                    self.process_expr(seen, init);
                }
                drop_proofs_reading(seen, d.local);
                return;
            }

            // A nested block is straight-line: its statements continue the
            // enclosing region, and what they prove still dominates what
            // follows the block.
            HirStmtKind::Block(b) | HirStmtKind::LeaveTry(b) => {
                self.process_block(seen, b);
                return;
            }

            // The condition is evaluated before either arm, so both arms
            // inherit it; each arm proves only for itself, hence the frame.
            HirStmtKind::If(i) => {
                self.process_expr(seen, &mut i.condition);
                seen.push();
                self.process_block(seen, &mut i.then_block);
                seen.pop();
                match &mut i.else_arm {
                    Some(HirElse::Block(b)) => {
                        seen.push();
                        self.process_block(seen, b);
                        seen.pop();
                    }
                    Some(HirElse::ElseIf(inner)) => {
                        seen.push();
                        self.process_stmt(seen, inner);
                        seen.pop();
                    }
                    None => {}
                }
                return;
            }

            // Neither evaluates anything nor invalidates anything — it only
            // makes the rest of the block unreachable, which cannot make an
            // earlier guard stop dominating a later access.
            HirStmtKind::Break | HirStmtKind::Continue => return,
            HirStmtKind::Error => return,
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_) => {}
        }

        // Barrier: a loop, a `return` / `throw`, a `try`, a compiler-inserted
        // release — any statement whose control flow this walk does not
        // model. Drop the dominators and re-enter its children fresh through
        // the canonical walker, whose exhaustive descent keeps a new
        // `HirStmtKind` visited (and conservatively treated) by construction.
        clear_all(seen);
        walk_hir_stmt_mut(self, stmt);
    }

    /// Walk `expr` in codegen-evaluation order, threading `seen` through the
    /// unconditionally-evaluated spine and stamping a dominated `arr[i]`
    /// guard `Elided`. A node with conditional or unordered children is a
    /// barrier: it clears `seen` and re-enters each child fresh.
    fn process_expr(&mut self, seen: &mut Domset, expr: &mut HirExpr) {
        match &mut expr.kind {
            // Side-effect-free leaves: no children, no reassignment, not a
            // conditional — thread straight through, leaving `seen` intact.
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::SelfExpr
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::Error => return,
            HirExprKind::Index(i) => {
                self.process_expr(seen, &mut i.receiver);
                self.process_expr(seen, &mut i.idx);
                if let Some(verdict) =
                    note_index(seen, &i.receiver, &i.idx, i.len_source, i.check.value)
                {
                    i.set_check(verdict);
                }
                return;
            }

            // Eager binaries evaluate both operands, left then right.
            HirExprKind::ArithBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }
            HirExprKind::CmpBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }
            HirExprKind::BitBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }

            // Single-child, unconditionally-evaluated wrappers.
            HirExprKind::Unary(u) => {
                self.process_expr(seen, &mut u.operand);
                return;
            }
            HirExprKind::Cast(c) => {
                self.process_expr(seen, &mut c.expr);
                return;
            }
            HirExprKind::TupleAccess { base, .. } => {
                self.process_expr(seen, base);
                return;
            }

            // The field load may be null-guarded (`SafeField`), but the
            // receiver is always evaluated, so threading it is sound.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.process_expr(seen, &mut f.receiver);
                return;
            }
            HirExprKind::Deref(inner) => {
                self.process_expr(seen, inner);
                return;
            }

            // Codegen resolves the target place (and its guard) before the
            // value, so walk the target first. A write to a binding or
            // through a `Field`/`Deref` place can change a tracked base or
            // index, so it clears the set; an element store does not.
            HirExprKind::Assign(a) => {
                self.process_lvalue(seen, &mut a.target);
                self.process_expr(seen, &mut a.value);
                if target_invalidates(&a.target) {
                    clear_all(seen);
                }
                return;
            }
            HirExprKind::Compound(c) => {
                self.process_lvalue(seen, &mut c.target);
                self.process_expr(seen, &mut c.value);
                if target_invalidates(&c.target) {
                    clear_all(seen);
                }
                return;
            }
            HirExprKind::IncDec(d) => {
                self.process_lvalue(seen, &mut d.target);
                if target_invalidates(&d.target) {
                    clear_all(seen);
                }
                return;
            }

            // Taking an address opens an invisible write channel.
            HirExprKind::AddrOf(inner) => {
                self.process_expr(seen, inner);
                clear_all(seen);
                return;
            }
            HirExprKind::EnumCtor { .. }
            | HirExprKind::ArrayLen(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_) => {}
        }

        // Barrier: a conditional / call / block / allocation / any node not
        // handled above. Its subtree does not share this straight-line
        // region — drop the dominators and re-enter each child fresh (the
        // default `visit_expr`). `walk_hir_expr_mut` keeps the descent
        // exhaustive, so a new `HirExprKind` still gets visited.
        clear_all(seen);
        walk_hir_expr_mut(self, expr);
    }

    /// Walk the receiver / index of an index lvalue in evaluation order and
    /// stamp the write's own guard `Elided` when a dominating access already
    /// covered it. Non-index lvalues thread their receiver only.
    fn process_lvalue(&mut self, seen: &mut Domset, lv: &mut HirLValue) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                len_source,
                ..
            } => {
                self.process_expr(seen, receiver);
                self.process_expr(seen, idx);
                if let Some(verdict) = note_index(seen, receiver, idx, *len_source, check.value) {
                    lv.set_index_check(verdict);
                }
            }
            HirLValue::Field { receiver, .. } => self.process_expr(seen, receiver),
            HirLValue::Deref(inner) => self.process_expr(seen, inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::{ArithOp, CmpOp, CompoundOp, IncDecOp};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness};

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCallExpr, HirCallTarget, HirCmpBinary, HirCompoundExpr,
        HirFieldExpr, HirIncDecExpr, HirIndexExpr,
    };
    use axle_hir::stmt::{HirIfStmt, HirLoopMeta, HirVariableDecl, HirWhileStmt};

    use super::*;

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn static_arr_ty() -> HirType {
        static_arr_ty_n(4)
    }

    /// A static `i32[n]` — the count is the guard's length, so a test that
    /// separates two arrays has to separate their counts.
    fn static_arr_ty_n(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    fn dyn_arr_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// `self.data` typed `i32[]` — a field-rooted dynamic-array receiver.
    fn self_field() -> HirExpr {
        node(
            dyn_arr_ty(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(node(HirType::Unit, HirExprKind::SelfExpr)),
                origin: TypeId::new(1),
                index: FieldIndex::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    /// `Local(id)` typed as `ty` — an array binding when `ty` is an array,
    /// else a scalar index read.
    fn local(id: u32, ty: HirType) -> HirExpr {
        node(ty, HirExprKind::Local(LocalId::new(id)))
    }

    fn int(n: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(n))
    }

    /// The length source lowering stamps for a receiver of this type — a
    /// static `T[N]` is its constant count, a dynamic `T[]` is its header,
    /// anything else carries no length. Mirrored here so a hand-built access
    /// carries the stamp the front end would have given it.
    fn stamped_len(recv: &HirExpr) -> HirLenSource {
        match &recv.ty {
            HirType::Array {
                size: ArraySize::Static(n),
                ..
            } => HirLenSource::Const(*n),
            HirType::Array {
                size: ArraySize::Dynamic,
                ..
            } => HirLenSource::Header,
            _ => HirLenSource::Unknown,
        }
    }

    /// `arr[idx]` with a fresh `Checked` guard and the length source its
    /// receiver type implies.
    fn index(recv: HirExpr, idx: HirExpr) -> HirExpr {
        let elem = HirType::I32;
        let len_source = stamped_len(&recv);
        node(
            elem,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source,
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `arr[idx] = value` as an expression, with a fresh `Checked` guard on
    /// the write's own target.
    fn store(recv: HirExpr, idx: HirExpr, value: HirExpr) -> HirExpr {
        let len_source = stamped_len(&recv);
        node(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(recv),
                    idx: Box::new(idx),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::conservative(BoundsCheckPolicy::Checked),
                    len_source,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        )
    }

    fn less(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn stmt(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, Span::dummy())
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        stmt(HirStmtKind::Expression(e))
    }

    fn block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// `if (cond) { then_stmts }` with no else arm.
    fn if_stmt(cond: HirExpr, then_stmts: Vec<HirStmt>) -> HirStmt {
        stmt(HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: block(then_stmts),
            else_arm: None,
        }))
    }

    /// `let l : i32 = init;`
    fn let_stmt(l: u32, init: HirExpr) -> HirStmt {
        stmt(HirStmtKind::VariableDecl(HirVariableDecl {
            local: LocalId::new(l),
            name: format!("l{l}"),
            ty: HirType::I32,
            init: Some(init),
            mutability: Mutability::default(),
        }))
    }

    /// `l = value;` — a binding write, the invalidating shape.
    fn assign_local_stmt(l: u32, value: HirExpr) -> HirStmt {
        expr_stmt(node(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(l)),
                value: Box::new(value),
            }),
        ))
    }

    fn run_on(expr: &mut HirExpr) {
        DomElision.visit_expr(expr);
    }

    fn run_on_block(b: &mut HirBlock) {
        DomElision.visit_block(b);
    }

    /// Read the `check` of an `Index` expression (panics in a test if the
    /// shape is wrong — a test panic is the assertion, CONV-033).
    fn check_of(e: &HirExpr) -> BoundsCheckPolicy {
        match &e.kind {
            HirExprKind::Index(i) => i.check.value,
            _ => panic!("expected Index, got {:?}", e.kind),
        }
    }

    /// Read the `check` of an `Index` **write target** out of a statement
    /// built by [`store`].
    fn store_check_of(s: &HirStmt) -> BoundsCheckPolicy {
        let HirStmtKind::Expression(e) = &s.kind else {
            panic!("expected an expression statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("expected Assign");
        };
        let HirLValue::Index { check, .. } = &a.target else {
            panic!("expected an Index target");
        };
        check.value
    }

    /// Read the `check` of a read `arr[i]` sitting as the RHS of the `k`-th
    /// statement's `less(_, arr[i])` condition — used on `if` statements.
    fn cond_index_check(s: &HirStmt) -> BoundsCheckPolicy {
        let HirStmtKind::If(i) = &s.kind else {
            panic!("expected an if statement");
        };
        let HirExprKind::CmpBinary(c) = &i.condition.kind else {
            panic!("expected a comparison condition");
        };
        check_of(&c.rhs)
    }

    #[test]
    fn test_dom_elision_duplicate_read_second_is_elided() {
        // `arr[i] + arr[i]` — the second, dominated read drops its guard.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a(), i()), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(b) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&b.lhs),
            BoundsCheckPolicy::Checked,
            "the dominating first read keeps its guard"
        );
        assert_eq!(
            check_of(&b.rhs),
            BoundsCheckPolicy::Elided,
            "the dominated second read is elided"
        );
    }

    #[test]
    fn test_dom_elision_write_dominates_rhs_read() {
        // `arr[i] = arr[i]` — codegen resolves the target place (guard)
        // before the value, so the RHS read is dominated and elided; the
        // write keeps its guard.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = store(a(), i(), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::Assign(asg) = &e.kind else {
            panic!("expected Assign");
        };
        let HirLValue::Index { check, .. } = &asg.target else {
            panic!("expected Index target");
        };
        assert_eq!(
            *check,
            Stamped::conservative(BoundsCheckPolicy::Checked),
            "the write's own guard (runtime-first) stays"
        );
        assert_eq!(
            check_of(&asg.value),
            BoundsCheckPolicy::Elided,
            "the dominated RHS read is elided"
        );
    }

    #[test]
    fn test_dom_elision_index_reassigned_between_stays_checked() {
        // `arr[i] + ((i = 0) + arr[i])` — the reassignment of `i` between the
        // two reads clears the dominator set, so the second read must keep
        // its guard (its index value changed).
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let reassign_i = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(int(0)),
            }),
        );
        let mut e = add(index(a(), i()), add(reassign_i, index(a(), i())));
        run_on(&mut e);
        let HirExprKind::ArithBinary(outer) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&outer.lhs),
            BoundsCheckPolicy::Checked,
            "first read keeps its guard"
        );
        let HirExprKind::ArithBinary(inner) = &outer.rhs.kind else {
            panic!("expected inner ArithBinary");
        };
        assert_eq!(
            check_of(&inner.rhs),
            BoundsCheckPolicy::Checked,
            "the read after `i = 0` must NOT be elided"
        );
    }

    #[test]
    fn test_dom_elision_distinct_const_lengths_stay_checked() {
        // `a[i] + b[i]` where `a : i32[4]` and `b : i32[8]` — two different
        // constants, so the second guard is a different comparison and the
        // first proves nothing about it.
        let a = local(0, static_arr_ty_n(4));
        let b = local(2, static_arr_ty_n(8));
        let i = || local(1, HirType::I32);
        let mut e = add(index(a, i()), index(b, i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(
            check_of(&bin.rhs),
            BoundsCheckPolicy::Checked,
            "a different constant length is a different guard — never elide"
        );
    }

    #[test]
    fn test_dom_elision_same_const_length_covers_a_second_array() {
        // `a[i] + b[i]` where both are `i32[4]`. A constant-length guard is
        // `icmp uge i, 4` — the base pointer is in the GEP, not in the
        // predicate — so the first comparison IS the second one. This is the
        // struct-of-arrays shape: one index, a row of same-capacity buffers.
        let a = local(0, static_arr_ty_n(4));
        let b = local(2, static_arr_ty_n(4));
        let i = || local(1, HirType::I32);
        let mut e = add(index(a, i()), index(b, i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(check_of(&bin.rhs), BoundsCheckPolicy::Elided);
    }

    #[test]
    fn test_dom_elision_distinct_header_arrays_stay_checked() {
        // The same two-array shape on runtime-length `T[]` receivers: the
        // guard loads each buffer's own header, so the base *is* part of the
        // predicate and one array cannot vouch for another.
        let a = local(0, dyn_arr_ty());
        let b = local(2, dyn_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a, i()), index(b, i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&bin.rhs),
            BoundsCheckPolicy::Checked,
            "a header length is read off the base — a different base is a different length"
        );
    }

    #[test]
    fn test_dom_elision_dynamic_receiver_duplicate_read_is_elided() {
        // `arr[i] + arr[i]` on a runtime-length `T[]`: both guards load the
        // same buffer's header word and compare the same index against it,
        // so the second is the identical predicate and drops.
        let a = || local(0, dyn_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a(), i()), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(check_of(&bin.rhs), BoundsCheckPolicy::Elided);
    }

    #[test]
    fn test_dom_elision_unguarded_receiver_stays_checked() {
        // A receiver with no length (`HirLenSource::Unknown`): codegen emits no
        // guard, so there is no predicate for a dominator to stand in for, and
        // a signature keyed on a length neither access has would let one
        // buffer vouch for another.
        let a = || local(0, HirType::HeapOwned(Box::new(HirType::I32)));
        let i = || local(1, HirType::I32);
        let mut e = add(index(a(), i()), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.rhs), BoundsCheckPolicy::Checked);
    }

    #[test]
    fn test_dom_elision_field_rooted_dynamic_duplicate_read_is_elided() {
        // `self.data[i] + self.data[i]` with `data : i32[]` — the dominant
        // shape in real programs, and the one a const-length-only rule left
        // entirely unserved.
        let i = || local(1, HirType::I32);
        let mut e = add(index(self_field(), i()), index(self_field(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(check_of(&bin.rhs), BoundsCheckPolicy::Elided);
    }

    #[test]
    fn test_dom_elision_field_rebound_between_dynamic_reads_stays_checked() {
        // `self.data[i]; self.data = other; self.data[i];` — the second access
        // reads a different buffer, so the first guard proves nothing about
        // it. The field write is what must drop the proof; without that, this
        // is an out-of-bounds read with no trap.
        let i = || local(1, HirType::I32);
        let write_field = expr_stmt(node(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(node(HirType::Unit, HirExprKind::SelfExpr)),
                    origin: TypeId::new(1),
                    index: FieldIndex::new(0),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(local(2, dyn_arr_ty())),
            }),
        ));
        let mut b = block(vec![
            expr_stmt(index(self_field(), i())),
            write_field,
            expr_stmt(index(self_field(), i())),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(second) = &b.stmts[2].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(second),
            BoundsCheckPolicy::Checked,
            "a rebound field names a different buffer — never elide"
        );
    }

    #[test]
    fn test_dom_elision_conditional_read_does_not_dominate() {
        // `(cond ? arr[i] : 0) ... arr[i]` via a ternary barrier: the read
        // inside the ternary is conditional and must not dominate a later
        // unconditional read. Modelled as `Ternary` then `arr[i]` under an
        // `add`; the ternary is a barrier that clears the set.
        use axle_hir::expr::HirConditional;
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let ternary = node(
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(node(HirType::Bool, HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(index(a(), i())),
                else_expr: Box::new(int(0)),
            }),
        );
        let mut e = add(ternary, index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&bin.rhs),
            BoundsCheckPolicy::Checked,
            "a read after a conditional read is not dominated by it"
        );
    }

    #[test]
    fn test_dom_elision_across_statements_second_read_is_elided() {
        // `arr[i]; arr[i];` as two statements of one block — the first runs
        // on every path to the second, so the second's guard is dropped.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![expr_stmt(index(a(), i())), expr_stmt(index(a(), i()))]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(first) = &b.stmts[0].kind else {
            panic!("expected an expression statement");
        };
        let HirStmtKind::Expression(second) = &b.stmts[1].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(check_of(first), BoundsCheckPolicy::Checked);
        assert_eq!(
            check_of(second),
            BoundsCheckPolicy::Elided,
            "a guard in an earlier statement dominates a later one"
        );
    }

    #[test]
    fn test_dom_elision_if_condition_guard_covers_the_then_body_write() {
        // `if (0 < arr[i]) { arr[i] = 0; }` — the dijkstra
        // `if (nd < dist[v]) { dist[v] = nd; }` shape. The condition's read
        // is guarded on every path into the body, so the write's own guard
        // is dominated and dropped; the condition's own guard stays.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![if_stmt(
            less(int(0), index(a(), i())),
            vec![expr_stmt(store(a(), i(), int(0)))],
        )]);
        run_on_block(&mut b);
        assert_eq!(
            cond_index_check(&b.stmts[0]),
            BoundsCheckPolicy::Checked,
            "the dominating condition read keeps its guard"
        );
        let HirStmtKind::If(i_stmt) = &b.stmts[0].kind else {
            panic!("expected an if statement");
        };
        assert_eq!(
            store_check_of(&i_stmt.then_block.stmts[0]),
            BoundsCheckPolicy::Elided,
            "the write inside the body is dominated by the condition's guard"
        );
    }

    #[test]
    fn test_dom_elision_branch_body_proof_does_not_escape_the_branch() {
        // `if (c) { arr[i]; } arr[i];` — the body may not run, so its guard
        // must NOT cover the read after the join.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            if_stmt(
                node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                vec![expr_stmt(index(a(), i()))],
            ),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(after) = &b.stmts[1].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(after),
            BoundsCheckPolicy::Checked,
            "a proof established inside a branch body must not survive the join"
        );
    }

    #[test]
    fn test_dom_elision_reassignment_inside_a_branch_kills_the_outer_proof() {
        // `arr[i]; if (c) { i = 0; } arr[i];` — the branch may reassign the
        // index, so the outer proof must be dropped even though the write
        // sits one frame deeper than the proof it invalidates.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            if_stmt(
                node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                vec![assign_local_stmt(1, int(0))],
            ),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(after) = &b.stmts[2].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(after),
            BoundsCheckPolicy::Checked,
            "a write inside a branch invalidates the enclosing region's proof"
        );
    }

    #[test]
    fn test_dom_elision_loop_body_does_not_inherit_the_preheader_proof() {
        // `arr[i]; while (c) { arr[i]; }` — the latch may move `i` before
        // the next iteration, which this forward walk does not model, so the
        // body's access must keep its guard.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            stmt(HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: block(vec![expr_stmt(index(a(), i()))]),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            })),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::While(w) = &b.stmts[1].kind else {
            panic!("expected a while statement");
        };
        let HirStmtKind::Expression(in_body) = &w.body.stmts[0].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(in_body),
            BoundsCheckPolicy::Checked,
            "a loop body is a fresh region — the preheader's guard does not carry in"
        );
    }

    #[test]
    fn test_dom_elision_index_rebound_by_a_let_stays_checked() {
        // `arr[i]; let i = 0; arr[i];` — the declaration rebinds the index
        // binding, so the proof that reads it stops holding.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            let_stmt(1, int(0)),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(after) = &b.stmts[2].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(after),
            BoundsCheckPolicy::Checked,
            "a rebinding of the index drops the proof that reads it"
        );
    }

    #[test]
    fn test_dom_elision_unrelated_let_between_two_reads_still_elides() {
        // `arr[i]; let t = 0; arr[i];` — the declaration binds a local no
        // signature reads, so the proof survives it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            let_stmt(7, int(0)),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        let HirStmtKind::Expression(after) = &b.stmts[2].kind else {
            panic!("expected an expression statement");
        };
        assert_eq!(
            check_of(after),
            BoundsCheckPolicy::Elided,
            "an unrelated rebinding leaves the proof intact"
        );
    }

    /// `l++;` — the increment form that writes its binding.
    fn inc_stmt(l: u32) -> HirStmt {
        expr_stmt(node(
            HirType::I32,
            HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(l)),
                op: IncDecOp::PostInc,
            }),
        ))
    }

    /// `l += value;` on a binding.
    fn compound_local_stmt(l: u32, value: HirExpr) -> HirStmt {
        expr_stmt(node(
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(l)),
                value: Box::new(value),
            }),
        ))
    }

    /// `recv[idx] += value;` — a compound store into an element, with a fresh
    /// `Checked` guard on its own target.
    fn compound_element_stmt(recv: HirExpr, idx: HirExpr, value: HirExpr) -> HirStmt {
        let len_source = stamped_len(&recv);
        expr_stmt(node(
            HirType::I32,
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Index {
                    receiver: Box::new(recv),
                    idx: Box::new(idx),
                    idx_signedness: IndexSignedness::default(),
                    check: Stamped::conservative(BoundsCheckPolicy::Checked),
                    len_source,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        ))
    }

    /// `&l;` — the address of a binding is taken, opening a write channel
    /// nothing in the walk can see.
    fn addr_of_stmt(l: u32) -> HirStmt {
        expr_stmt(node(
            HirType::I32,
            HirExprKind::AddrOf(Box::new(local(l, HirType::I32))),
        ))
    }

    /// `*p = value;` — a store through a pointer binding.
    fn deref_store_stmt(p: u32, value: HirExpr) -> HirStmt {
        expr_stmt(node(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(p, HirType::I32))),
                value: Box::new(value),
            }),
        ))
    }

    /// `f();` — a call with no arguments.
    fn call_stmt() -> HirStmt {
        expr_stmt(node(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        ))
    }

    /// `if (cond) { then_stmts } else <else_arm>`.
    fn if_else_stmt(cond: HirExpr, then_stmts: Vec<HirStmt>, else_arm: HirElse) -> HirStmt {
        stmt(HirStmtKind::If(HirIfStmt {
            condition: cond,
            then_block: block(then_stmts),
            else_arm: Some(else_arm),
        }))
    }

    /// The constant `true`, a condition whose evaluation reads nothing.
    fn truth() -> HirExpr {
        node(HirType::Bool, HirExprKind::BoolLiteral(true))
    }

    /// The `check` of the expression statement at `k`, which must be a bare
    /// read `arr[i]`.
    fn read_check_at(b: &HirBlock, k: usize) -> BoundsCheckPolicy {
        let HirStmtKind::Expression(e) = &b.stmts[k].kind else {
            panic!("expected an expression statement at {k}");
        };
        check_of(e)
    }

    #[test]
    fn test_dom_elision_increment_between_reads_stays_checked() {
        // `arr[i]; i++; arr[i]` — the increment writes the index binding, so the
        // second read names an element the proof does not cover.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            inc_stmt(1),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "an increment of the index binding drops the proof that reads it"
        );
    }

    #[test]
    fn test_dom_elision_read_of_another_element_keeps_the_proof() {
        // The positive twin of the increment case: a read writes nothing, so an
        // unrelated read between two identical ones must not disarm the proof.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            expr_stmt(index(a(), int(0))),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Elided,
            "a read is not a write, so the proof of `arr[i]` survives it"
        );
    }

    #[test]
    fn test_dom_elision_compound_assign_to_index_stays_checked() {
        // `i += 1` is a write to the binding, not an element store.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            compound_local_stmt(1, int(1)),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a compound write to the index binding invalidates the proof"
        );
    }

    #[test]
    fn test_dom_elision_compound_store_to_element_keeps_the_proof() {
        // `arr[0] += 1` writes an element: base, index and length are untouched,
        // so the earlier proof of `arr[i]` still holds.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            compound_element_stmt(a(), int(0), int(1)),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Elided,
            "an element store does not move the base, the index or the length"
        );
    }

    #[test]
    fn test_dom_elision_address_taken_between_reads_stays_checked() {
        // `&i` opens a write channel the walk cannot follow, so it must clear
        // every proof, including the one on `i` that precedes it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            addr_of_stmt(1),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "taking the index's address is an invisible write"
        );
    }

    #[test]
    fn test_dom_elision_address_taken_in_a_branch_kills_the_outer_proof() {
        // The address is taken inside an arm, so the clear must reach the frame
        // the proof was made in, not only the arm's own frame.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            if_stmt(truth(), vec![addr_of_stmt(1)]),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a write inside a branch sweeps the enclosing region's proofs too"
        );
    }

    #[test]
    fn test_dom_elision_array_rebound_between_dynamic_reads_stays_checked() {
        // `a = b;` rebinds the array, so the header the second guard loads is
        // another buffer's: the proof on `a` must not survive.
        let a = || local(0, dyn_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            assign_local_stmt(0, local(2, dyn_arr_ty())),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a rebinding of the array drops the header proof that reads it"
        );
    }

    #[test]
    fn test_dom_elision_store_through_pointer_between_reads_stays_checked() {
        // `*p = 9` may write the index binding through an alias taken earlier,
        // so a store through a deref is a barrier like any other binding write.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            deref_store_stmt(2, int(9)),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a store through a pointer can rewrite the index"
        );
    }

    #[test]
    fn test_dom_elision_call_between_reads_stays_checked() {
        // A call may write any binding reachable from the callee, so it is a
        // barrier even when its arguments are empty.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            call_stmt(),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a call is a barrier to every proof"
        );
    }

    #[test]
    fn test_dom_elision_read_in_else_block_does_not_dominate_the_join() {
        // The else arm may not run, so its read cannot cover the read after the
        // join, which runs on either path.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            if_else_stmt(
                truth(),
                vec![],
                HirElse::Block(block(vec![expr_stmt(index(a(), i()))])),
            ),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 1),
            BoundsCheckPolicy::Checked,
            "a proof made inside an else block must not escape it"
        );
    }

    #[test]
    fn test_dom_elision_read_in_else_if_arm_does_not_dominate_the_join() {
        // The `else if` arm is a nested `if`: its frame has to die at the pop
        // just as a plain else block's does.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let inner = if_stmt(truth(), vec![expr_stmt(index(a(), i()))]);
        let mut b = block(vec![
            if_else_stmt(truth(), vec![], HirElse::ElseIf(Box::new(inner))),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 1),
            BoundsCheckPolicy::Checked,
            "a proof made inside an `else if` arm must not escape it"
        );
    }

    #[test]
    fn test_dom_elision_condition_read_reaches_the_else_arm() {
        // `if (0 < arr[i]) {…} else { arr[i]; }` — the condition is evaluated
        // before either arm, so the else arm's read is dominated by it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![if_else_stmt(
            less(int(0), index(a(), i())),
            vec![],
            HirElse::Block(block(vec![expr_stmt(index(a(), i()))])),
        )]);
        run_on_block(&mut b);
        assert_eq!(
            cond_index_check(&b.stmts[0]),
            BoundsCheckPolicy::Checked,
            "the condition's own guard stays"
        );
        let HirStmtKind::If(branch) = &b.stmts[0].kind else {
            panic!("expected an if statement");
        };
        let Some(HirElse::Block(else_block)) = &branch.else_arm else {
            panic!("expected a terminal else block");
        };
        assert_eq!(
            read_check_at(else_block, 0),
            BoundsCheckPolicy::Elided,
            "the condition ran before either arm, so the else read is dominated"
        );
    }

    #[test]
    fn test_dom_elision_reassignment_in_a_nested_block_kills_the_outer_proof() {
        // A bare `{ i = 0; }` continues the enclosing region, so its write must
        // reach the proof made before it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            stmt(HirStmtKind::Block(block(vec![assign_local_stmt(
                1,
                int(0),
            )]))),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Checked,
            "a nested block shares the region, so its write kills the proof"
        );
    }

    #[test]
    fn test_dom_elision_different_index_local_stays_checked() {
        // `arr[i]; arr[j];` with `j` a distinct binding — the same array and the
        // same constant length, but a different value, so no proof covers it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let j = || local(3, HirType::I32);
        let mut b = block(vec![expr_stmt(index(a(), i())), expr_stmt(index(a(), j()))]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 1),
            BoundsCheckPolicy::Checked,
            "a different index binding names a different value"
        );
    }

    #[test]
    fn test_dom_elision_index_expression_differs_stays_checked() {
        // `arr[i]; arr[i + 1];` — the wider index is not the same predicate, and
        // keying the sum by its left operand alone would wrongly match it.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            expr_stmt(index(a(), add(i(), int(1)))),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 1),
            BoundsCheckPolicy::Checked,
            "`arr[i + 1]` is a different comparison from `arr[i]`"
        );
    }

    #[test]
    fn test_dom_elision_store_guard_dominates_a_later_read() {
        // The write's own guard runs first on every path, so a later read of the
        // same element is covered by it: the positive twin of the write cases.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(store(a(), i(), int(1))),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 1),
            BoundsCheckPolicy::Elided,
            "a store's guard establishes the proof for later reads"
        );
    }

    #[test]
    fn test_dom_elision_element_store_keeps_the_header_proof() {
        // On a runtime-length array the element store leaves the header word
        // alone, so the proof a read made on that header survives the store.
        let a = || local(0, dyn_arr_ty());
        let i = || local(1, HirType::I32);
        let mut b = block(vec![
            expr_stmt(index(a(), i())),
            expr_stmt(store(a(), int(0), int(5))),
            expr_stmt(index(a(), i())),
        ]);
        run_on_block(&mut b);
        assert_eq!(
            read_check_at(&b, 2),
            BoundsCheckPolicy::Elided,
            "a store into a dynamic array does not rewrite its header"
        );
    }
}
